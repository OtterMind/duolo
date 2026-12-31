//! 任务的事件流和远程命令（手机端的基础，见 docs/architecture.md「手机端」）。
//!
//! 事件来自三处：Agent 自己写的会话记录（对话和工具调用）、终端画面（状态、等你选的提示）、
//! 引擎自己（任务建好、改名、审阅、改动统计）。界面定期调用 [`Engine::poll_events`] 取新事件。
//! 别的设备能对这台电脑做的事（`Command`）统一由 [`crate::ops::execute`] 执行。

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use duolo_agent::{Entry, Home, HookEvent, Sessions, Watch};
use duolo_chat::{Attachment, Outgoing};
use duolo_core::{AgentKey, AgentRole, EventKind, Image, Speaker, State, TaskEvent, TaskId, UserError};
use duolo_pty::{AgentState, Reported, Session};

use crate::diffs::Need;
use crate::engine::Engine;
use crate::events::EventLog;
use crate::prompt::{is_choosing, last_rows, parse_prompt, shows_choosing_words, shows_declared_choice, Prompt};
use crate::status::AgentStatus;

/// 状态要稳定这么久才记成事件。
const STATUS_SETTLE: Duration = Duration::from_millis(1500);
/// 认不出要选什么时，给手机看终端底部多少行（见 [`Engine::waiting_screen`]）。
const SCREEN_LINES: usize = 16;
/// The bottom rows where an agent's dialogs are (as `duolo_pty` looks for them).
const DIALOG_ROWS: usize = 14;
/// How long queued messages wait after a terminal Enter submission for the agent to report working on it, so a message
/// is not typed into the box while that turn starts. (Each report goes to its own Enter anyway, see [`Turns`].)
const AWAITING_WORKING_WINDOW: Duration = Duration::from_secs(5);

/// How long after a command changing the model was typed (or its question answered) nothing else is: it may first ask
/// whether to switch, a moment later, and the next Enter would answer that.
pub(crate) const SWITCH_SETTLES: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 2000 });
/// How long after the command that question is answered for the user (as long as Orca looks for it).
const SWITCH_ASKS: Duration = Duration::from_secs(5);

/// Between a command that opens a menu and its Enter ([`Engine::type_menu`]): Codex takes one right behind quick keys
/// for a line break of a paste.
const MENU_ENTER_AFTER: Duration = Duration::from_millis(150);
/// How long after the last key in it a menu Duolo opened counts as open, when nothing says the user left it: the
/// command may have opened none, and messages don't wait forever.
pub(crate) const MENU_STAYS: Duration = Duration::from_secs(5 * 60);
/// How long the commands after it wait for the agent to take them.
pub(crate) const SWITCH_WAITS: Duration = Duration::from_secs(60);

/// Duolo opened one of the agent's own menus ([`Engine::type_menu`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct InMenu {
    process: u64,
    /// The last key the user pressed there, or when it was opened.
    pub(crate) used: Instant,
    /// When the user pressed Enter or Esc there, clicked, or chose by a number. Another list may follow (Codex asks
    /// for the level after the model), so nothing is typed for [`SWITCH_SETTLES`]; from then on the screen tells, by
    /// the agent's `choosing` or `[models.switch].menus`.
    left: Option<Instant>,
    /// The user clicked there: with which menu on the screen, if any declared one (see [`Engine::poll_menus`]).
    clicked: Option<Option<usize>>,
}

/// A command changing the model was typed into a terminal ([`Engine::poll_switches`]).
#[derive(Debug, Clone)]
pub(crate) struct Switching {
    process: Option<u64>,
    /// When, or when its question was answered.
    pub(crate) at: Instant,
    /// Its question may still come, and is Duolo's to answer: the user has pressed no key since.
    asks: bool,
    /// Commands to type once it settled, one at a time.
    then: Vec<String>,
}

/// How long after the user's last keystroke in an input box a message waits before going after what they typed:
/// a draft left there doesn't hold messages back (as in Orca), but a sentence being typed isn't cut off.
pub(crate) const TYPING_PAUSE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 3 });
/// How long an Enter waits for the working report it started: one that started nothing (an empty box, a command that
/// runs no turn) must not take a later turn for its own. Generous: a late report is still that Enter's.
const TURN_CLAIM_EXPIRY: Duration = Duration::from_secs(60);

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
    pub(crate) catch_up: HashMap<AgentKey, crate::kept::CatchUp>,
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
    /// Messages waiting until the agent is ready to accept them.
    pub(crate) pending: HashMap<AgentKey, Vec<Outgoing>>,
    /// Review findings carried by messages still queued or in flight, marked sent once actually delivered.
    pub(crate) pending_findings: HashMap<AgentKey, Vec<PendingFindings>>,
    /// Delivered review findings whose `mark_findings_sent` store write failed and will be retried on poll.
    pub(crate) unsaved_findings: Vec<(TaskId, u32, Vec<u32>)>,
    /// The last number given to a message whose delivery is followed ([`Outgoing::delivery`]).
    pub(crate) next_delivery: u64,
    /// The last [`Held::id`] given.
    last_held: u64,
    /// Which findings this process last saved as waiting ([`Engine::sync_queued_marks`]); None until it first did.
    pub(crate) marked: Option<HashMap<TaskId, HashMap<u32, HashSet<u32>>>>,
    /// Messages Duolo queued on its own (a start's prompt to paste, a resume note, a brief), by number: not the user's
    /// to see waiting or to cancel. One number per start or note, kept for the life of the app.
    pub(crate) own_queued: HashSet<u64>,
    /// The number of the prompt `key`'s last start gave it to send (pasted once ready, or a chat's first message).
    pub(crate) start_prompt: HashMap<AgentKey, u64>,
    /// Which Enter each working report of an agent's terminal answers (see [`Turns`]).
    pub(crate) enters: HashMap<AgentKey, Turns>,
    /// Images of messages typed into an agent's terminal, with the text typed, until the agent's record of the
    /// message is read back (see `record`): the agent's record has no images, or only their paths. A chat says what
    /// it sent itself (`Update::Sent`).
    sent_images: HashMap<AgentKey, VecDeque<SentImages>>,
    /// A command to type into a shell once it is ready, without Enter (see `early_exit`).
    pub(crate) typed: HashMap<AgentKey, String>,
    /// Original text and audit details for sent prompts awaiting their transcript echo.
    rewrites: HashMap<AgentKey, std::collections::VecDeque<(String, duolo_core::PromptTransform)>>,
    /// The event of the last message each chat was sent.
    pub(crate) last_sent: HashMap<AgentKey, u64>,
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
    /// Agents whose input box has something Duolo didn't send (see [`Held`]).
    pub(crate) held: HashMap<AgentKey, Held>,
    /// The model of each terminal's agent that was just changed (see [`Switching`]).
    pub(crate) switched: HashMap<AgentKey, Switching>,
    /// The agents whose own menu Duolo opened ([`Engine::type_menu`]).
    pub(crate) in_menu: HashMap<AgentKey, InMenu>,
    /// The form each terminal agent asks, from its hooks (see [`HookForm`]).
    pub(crate) forms: HashMap<AgentKey, HookForm>,
    /// A form's answers Duolo is pressing in an agent's terminal (see [`Typing`]).
    pub(crate) typing: HashMap<AgentKey, Typing>,
    /// Keeps the waiting messages in a file (see `crate::waiting`); None in a process that doesn't run the agents.
    pub(crate) waiting: Option<crate::waiting::Keeper>,
    /// Agents a test says take no message now, to have messages queue.
    #[cfg(test)]
    pub(crate) closed: HashSet<AgentKey>,
}

/// Where [`Engine::keep_forms`] keeps it.
const FORM_NOTE: &str = "form";

/// A form an agent asks in its terminal, told by its `PreToolUse` hook (see `duolo_agent::ask`), until the tool's
/// `PostToolUse`. It is answered from the form (all at once, pressed a step at a time) once its screen takes keys.
/// Kept with the terminal for the next Duolo ([`Engine::keep_forms`]): fields are only added.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct HookForm {
    /// The tool call.
    id: String,
    tool: String,
    questions: Vec<duolo_core::Question>,
    // Once the selection has changed, replaying the form from its first row could submit the wrong option.
    manual: bool,
}

/// Keys being pressed in an agent's terminal, a step at a time: a form's answers (its `ask.step_ms` apart), as its own
/// selector takes them, or a command opening a menu ([`Engine::type_menu`]). Dropped when its process changes or the
/// user presses a key.
#[derive(Debug)]
pub(crate) struct Typing {
    steps: VecDeque<duolo_agent::ask::Step>,
    gap: Duration,
    next: Instant,
    process: Option<u64>,
}

impl LiveState {
    /// Agent keys with live watchers, pending/in-flight messages, or prompt rewrites that must be handed over when
    /// retired.
    pub(crate) fn tracked_keys(&self) -> impl Iterator<Item = AgentKey> + '_ {
        self.watchers
            .keys()
            .chain(self.pending.keys())
            .chain(self.pending_findings.keys())
            .chain(self.start_prompt.keys())
            .chain(self.submitting.keys())
            .chain(self.held.keys())
            .chain(self.rewrites.keys())
            .copied()
    }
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
    /// How many times the agent had reported working at the paste: more since means it took the message, when its
    /// Enter could not be followed ([`Submitting::claim`]).
    pub(crate) working: u64,
    /// Its Enter, once pressed, waiting for the working report that answers it ([`Turns`]).
    pub(crate) claim: Option<u64>,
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
        Self {
            message: message.into(),
            retry,
            sent: now,
            pressed: now,
            delay,
            written: None,
            process,
            working,
            claim: None,
        }
    }
}

/// Each working report of an agent's terminal goes to the Enter it answers: the oldest one still waiting, pressed
/// before the report (the way Orca correlates a prompt with the turn it started). One report answers one Enter; a
/// report no Enter waits for is a turn of its own (a background job, a hook, the user answering a dialog). So a late
/// report of an earlier Enter is never taken for a later message's, nor for a draft typed meanwhile going.
#[derive(Debug, Default)]
pub(crate) struct Turns {
    /// The process the counts are of ([`Engine::session_id`]).
    process: Option<u64>,
    /// Working reports handed out so far.
    seen: u64,
    /// Enters waiting for their report, oldest first: a number of their own and when they were pressed.
    waiting: VecDeque<(u64, Instant)>,
    /// The latest Enters reports went to (an Enter that waited too long got none, though a later one did).
    answered: VecDeque<u64>,
    next: u64,
}

/// Where a message carrying review findings currently sits before delivery is confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FindingsDelivery {
    /// Sitting in [`LiveState::pending`] (terminal or starting chat).
    Queued,
    /// Pasted into a terminal, waiting for its delayed Enter ([`LiveState::submitting`] / [`LiveState::held`]).
    AwaitingEnter,
    /// Handed to [`duolo_chat::Chat::send`], waiting for `Update::Sent`.
    InChat,
}

/// What a start does with the agent's first prompt (see [`Engine::start_prompt_goes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartPrompt {
    Later(FindingsDelivery),
    Given,
    None,
}

/// Review findings waiting until the message carrying them is actually delivered. The message is known by its
/// number ([`Outgoing::delivery`]), never by its words: another message (rewritten by a hook) may say the same.
#[derive(Debug, Clone)]
pub(crate) struct PendingFindings {
    pub(crate) round: u32,
    pub(crate) items: Vec<u32>,
    pub(crate) delivery: u64,
    pub(crate) state: FindingsDelivery,
}

/// The input box has something Duolo didn't send: the user typed into it, or Duolo's own message is there and its
/// Enter could not be confirmed. Duolo never presses Enter over the user's typing; the next message goes after what
/// is there and its Enter sends both, as in Orca ([`Engine::take_over_input_box`]). The user's own Enter or Ctrl+C,
/// or "Send now", releases it too. The agent starting to work does not: a background job or a hook starts turns too.
#[derive(Debug)]
pub(crate) struct Held {
    /// Tells it from what the box held before and what it will hold next ([`Engine::input_held_id`]).
    id: u64,
    process: Option<u64>,
    /// Duolo's own Enter, pressed but not known to be taken, with nothing typed over it since: the report answering
    /// it means its message went.
    claim: Option<u64>,
    /// Duolo's own message, when its Enter was never pressed: not sent, it goes to the next process.
    unsent: Option<Outgoing>,
    /// When the user last typed into the box ([`TYPING_PAUSE`]); None when only Duolo's own message is there.
    typed: Option<Instant>,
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
    /// Not the input box: answers the terminal gives the agent (where the cursor is), navigation, focus, UI toggles.
    Other,
}

fn keystrokes(bytes: &[u8], newline: &[u8], arrows_scroll: bool) -> Keystrokes {
    match bytes {
        [] => Keystrokes::Other,
        [0x03] => Keystrokes::Clear,
        _ if !newline.is_empty() && bytes.ends_with(newline) => Keystrokes::Edit,
        _ if bytes.ends_with(b"\r") || is_kitty_enter(bytes) => Keystrokes::Send,
        _ if leaves_the_input_box(bytes, arrows_scroll) => Keystrokes::Other,
        _ => Keystrokes::Edit,
    }
}

/// Plain Enter encoded with the Kitty keyboard protocol (no modifiers).
fn is_kitty_enter(bytes: &[u8]) -> bool {
    bytes.ends_with(b"\x1b[13u") || bytes.ends_with(b"\x1b[13;1u")
}

/// Bytes that do not change what is in the input box: the terminal's answers to the agent (where the cursor is,
/// focus, device attributes, colors, Kitty capability queries), mouse reports, moving the cursor along the line,
/// function keys, Shift+Tab mode toggles, and non-editing UI/navigation control keys.
/// Every one of them must be safe: Up and Down bring earlier messages into the input box unless the terminal is in
/// the alternate screen without mouse tracking (where wheel scrolls emit Up/Down), the keypad types digits, Delete
/// (`ESC[3~`) and Alt+Backspace (`ESC DEL`) change it, and so does what is not known.
fn leaves_the_input_box(bytes: &[u8], arrows_scroll: bool) -> bool {
    let mut rest = bytes;
    while !rest.is_empty() {
        let len = match rest {
            [0x1b] => 1,
            // Line navigation (Ctrl+A/B/E/F), redraw (Ctrl+L), and TUI view toggles (Ctrl+O/T).
            [0x01 | 0x02 | 0x05 | 0x06 | 0x0c | 0x0f | 0x14, ..] => 1,
            // SS3: Left, Right, Home, End and F1-F4 in application mode (Up/Down only when wheel scrolls with arrows).
            [0x1b, b'O', b'C' | b'D' | b'H' | b'F' | b'P' | b'Q' | b'R' | b'S', ..] => 3,
            [0x1b, b'O', b'A' | b'B', ..] if arrows_scroll => 3,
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
                    b'A' | b'B' => arrows_scroll,
                    b'C' | b'D' | b'H' | b'F' | b'P' | b'Q' | b'S' | b'Z' => true,
                    b'R' | b'I' | b'O' | b'c' | b'n' | b'y' | b't' => true,
                    b'u' => params.starts_with(b"?"),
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
    let mine = state.task(key.task).map(|t| folder(t.folder()));
    state
        .tasks
        .iter()
        .filter(move |t| t.id == key.task || mine.as_ref().is_some_and(|m| folder(t.folder()) == *m))
        .flat_map(move |t| t.agents.iter().chain(&t.retired).filter(move |a| t.key(a.id) != key))
        .filter_map(|a| a.session.as_deref())
}

/// Another agent of the same kind works in the same folder as `key`'s, so the latest session there may be its: one
/// in the same task (a reviewer), or any agent of another task there (see [`folder_sessions`]). One of a task
/// closed already is not known any more.
pub(crate) fn shares_folder(state: &State, key: AgentKey) -> bool {
    let Some(task) = state.task(key.task) else { return false };
    let kind = task.agent(key.agent).map(|a| &a.kind);
    let mine = folder(task.folder());
    task.agents.iter().any(|a| a.id != key.agent && Some(&a.kind) == kind)
        || state.tasks.iter().any(|t| t.id != key.task && folder(t.folder()) == mine)
}

fn folder(path: &std::path::Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The prompt a task still waits on ([`EventKind::Prompt`]): its number and what it asks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DigestPrompt {
    pub seq: u64,
    pub question: String,
    pub detail: String,
    pub options: Vec<String>,
    pub questions: Vec<duolo_core::Question>,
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
    pub prompt: Option<DigestPrompt>,
    /// 改动统计：文件数、增加的行、删掉的行。
    pub diff: Option<(u32, u32, u32)>,
    /// 你最后一次给 Agent 发消息的时间（Unix 毫秒），没发过时为 0。
    pub user_at: u64,
    /// Like `user_at`, without what automations and watched reviews sent in the user's place.
    pub by_hand_at: u64,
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
    /// In a new session, as the new account can't open the old one's conversations.
    pub apart: bool,
    pub resumed: bool,
    /// `from` didn't run out, its sign-in expired.
    pub signed_out: bool,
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
    pub(crate) fn apply(&mut self, event: &TaskEvent) {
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
                    if !crate::automation::sent_by_automation(text) && !crate::review_watch::sent_by_watch(text) {
                        self.by_hand_at = self.by_hand_at.max(event.at);
                    }
                }
            }
            EventKind::Prompt { question, detail, options, questions, .. } => {
                self.prompt = Some(DigestPrompt {
                    seq: event.seq,
                    question: question.clone(),
                    detail: detail.clone(),
                    options: options.clone(),
                    questions: questions.clone(),
                });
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
            EventKind::AccountSwitched { agent, from, to, fresh, apart, resumed, signed_out } => {
                self.switched = Some(Switched {
                    seq: event.seq,
                    agent: *agent,
                    from: from.clone(),
                    to: to.clone(),
                    fresh: *fresh,
                    apart: *apart,
                    resumed: *resumed,
                    signed_out: *signed_out,
                    spoken: false,
                });
            }
            EventKind::ModelUnavailable { agent, model } => {
                self.model_unavailable = Some((event.seq, *agent, model.clone()));
            }
            // The last thing a phone's list and notification say: why the turn came back with nothing.
            EventKind::AgentError { text, .. } => {
                self.last.clone_from(text);
                self.last_at = event.at;
                self.last_from_user = false;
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
            catch_up: HashMap::new(),
            status: HashMap::new(),
            status_since: HashMap::new(),
            turns: HashMap::new(),
            settling: HashMap::new(),
            prompt: HashMap::new(),
            diff: HashMap::new(),
            pending: HashMap::new(),
            pending_findings: HashMap::new(),
            unsaved_findings: Vec::new(),
            enters: HashMap::new(),
            next_delivery: 0,
            last_held: 0,
            own_queued: HashSet::new(),
            marked: None,
            start_prompt: HashMap::new(),
            sent_images: HashMap::new(),
            typed: HashMap::new(),
            rewrites: HashMap::new(),
            last_sent: HashMap::new(),
            settled: HashSet::new(),
            home: agent_home(),
            digests: HashMap::new(),
            dispatched: HashMap::new(),
            notices: HashMap::new(),
            stopped: Vec::new(),
            run_stops: Vec::new(),
            submitting: HashMap::new(),
            held: HashMap::new(),
            switched: HashMap::new(),
            in_menu: HashMap::new(),
            forms: HashMap::new(),
            typing: HashMap::new(),
            waiting: None,
            #[cfg(test)]
            closed: HashSet::new(),
        }
    }
}

impl Engine {
    /// 收集新事件并记下来，返回这次新增的（界面每次刷新时调用）。
    pub fn poll_events(&mut self) -> Vec<TaskEvent> {
        self.poll_foreign_events();
        self.poll_hooks();
        self.keep_forms();
        self.poll_transcripts();
        self.poll_chats();
        self.poll_agent_states();
        self.poll_held();
        self.poll_submits();
        self.poll_switches();
        self.poll_menus();
        self.sweep_findings();
        self.retry_unsaved_findings();
        self.sync_queued_marks();
        self.poll_typing();
        self.follow_up_dispatched();
        self.follow_up_automations();
        self.poll_diffs();
        self.save_waiting_messages();
        std::mem::take(&mut self.live.fresh)
    }

    /// Work that is due by the clock rather than by a [`Engine::changes`] raise: a status settling before it is
    /// recorded, an Enter still to press, a review running, a change count waiting out the gap after the last one.
    /// Whoever calls [`Engine::poll_events`] keeps calling it often while this is true.
    pub fn busy(&self) -> bool {
        // Only an agent still there settles: one stopped without being forgotten never does.
        let live = |key: &AgentKey| self.sessions.contains_key(key) || self.chats.contains_key(key);
        self.live.log.has_deferred()
            || self.live.settling.keys().any(live)
            || !self.live.submitting.is_empty()
            // Messages waiting out the time after an Enter (`accepts_message`): looked at again when it is up.
            || self.live.enters.iter().any(|(key, turns)| {
                self.live.pending.contains_key(key)
                    && turns.waiting.back().is_some_and(|(_, at)| at.elapsed() < AWAITING_WORKING_WINDOW)
            })
            // Messages waiting for the user to stop typing (`accepts_message`): looked at again once they have.
            || self.live.held.iter().any(|(key, held)| self.live.pending.contains_key(key) && Self::still_typing(held))
            // A change of the model that may still ask something, and messages waiting it out.
            || !self.live.switched.is_empty()
            || self.live.in_menu.iter().any(|(key, menu)| {
                let awaited = menu.clicked.is_some() || self.live.pending.contains_key(key);
                awaited && menu.left.is_some_and(|at| at.elapsed() < SWITCH_SETTLES)
            })
            || !self.live.typing.is_empty()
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
        let written = self.live.log.flush(false);
        // The lock covers the entire batch for a task. The last prompt, review or wait has the current ID.
        for event in &written {
            match event.kind {
                EventKind::Prompt { agent, .. } => {
                    if let Some(prompt) = self.live.prompt.get_mut(&AgentKey { task: event.task, agent }) {
                        prompt.seq = Some(event.seq);
                    }
                }
                EventKind::ReviewStarted { .. } => self.set_review_run(event.task, event.seq),
                EventKind::NoAccountLeft { .. } | EventKind::AccountSwitched { .. } => {
                    self.accounts.limits.recorded(event);
                }
                _ => {}
            }
        }
        // Writers that went first were read under the lock. A later writer may already have appended again.
        let mut events = self.live.log.foreign(&[]);
        events.extend(written);
        events.extend(self.live.log.foreign(&tasks));
        for event in events {
            self.digest_event(&event);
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

    /// [`Engine::touched_at`] without what automations and watched reviews sent: when the user last did something in it themselves.
    pub fn used_at(&mut self, task: TaskId) -> u64 {
        let created = self.state().task(task).map_or(0, |t| t.created_at * 1000);
        self.digest(task).by_hand_at.max(created)
    }

    /// 任务事件的摘要。第一次要时读一遍事件文件，之后跟着新事件更新。
    fn digest_event(&mut self, event: &TaskEvent) {
        if matches!(event.kind, EventKind::Rewound { .. }) {
            // What came last is something from before: read again when asked for.
            self.live.digests.remove(&event.task);
        } else if let Some(digest) = self.live.digests.get_mut(&event.task) {
            digest.apply(event);
        }
    }

    pub fn digest(&mut self, task: TaskId) -> Digest {
        if let Some(digest) = self.live.digests.get(&task) {
            return digest.clone();
        }
        let mut digest = Digest::default();
        for event in duolo_core::without_rewound(self.live.log.since(task, 0).unwrap_or_default()) {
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
        let event = match self.live.log.record(task, kind) {
            Ok(Some(event)) => event,
            Ok(None) => {
                self.changes.raise();
                return None;
            }
            Err(err) => {
                eprintln!("cannot record event for task {}: {err:#}", task.0);
                duolo_core::errors::failed("events.write", &err);
                return None;
            }
        };
        let seq = event.seq;
        self.digest_event(&event);
        self.live.fresh.push(event);
        // Recorded outside a snapshot round (a review started by a command): shown at the next one, now.
        self.changes.raise();
        Some(seq)
    }

    /// Follows the agent's transcript from its start on; `resumed`: its earlier session's.
    pub(crate) fn watch_transcript(&mut self, key: AgentKey, resumed: bool) {
        self.live.catch_up.remove(&key);
        self.watch_transcript_since(key, resumed, None, None);
    }

    /// The same, for an agent that went on meanwhile (see `kept.rs`): also what was written `since` then. What was
    /// written after Duolo `left` is known to be new.
    pub(crate) fn watch_transcript_since(
        &mut self,
        key: AgentKey,
        resumed: bool,
        since: Option<std::time::SystemTime>,
        left: Option<std::time::SystemTime>,
    ) {
        let Some(task) = self.state.task(key.task) else { return };
        let own = task.agent(key.agent).and_then(|a| a.session.clone()).filter(|_| resumed);
        let pinned = task.agent(key.agent).is_some_and(|a| a.imported);
        let others = folder_sessions(&self.state, key).map(str::to_string).collect();
        let sessions = Sessions { own, pinned, others, since, left };
        match self
            .plugin_of(key)
            .ok()
            .and_then(|plugin| plugin.watch(task.folder(), &self.home_of(key), sessions, self.agents.env_remove()))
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

    fn poll_transcripts(&mut self) {
        let mut found = Vec::new();
        let mut sessions = Vec::new();
        for (key, watch) in &self.live.watchers {
            found.extend(watch.take_found().into_iter().map(|entry| (*key, entry)));
            if let Some(id) = watch.session() {
                sessions.push((*key, id));
            }
        }
        self.remember_sessions(sessions);
        self.live.catch_up.retain(|_, catch_up| !catch_up.is_over());
        for (key, found) in found {
            if self.live.catch_up.get_mut(&key).is_some_and(|catch_up| catch_up.knows(&found)) {
                continue;
            }
            let entry = found.entry;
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
                Entry::Tool { tool, target } => EventKind::Tool { agent: key.agent, tool, target, call: None },
            };
            self.record(key.task, kind);
        }
    }

    /// The events the agents' hooks wrote (see `duolo_core::hook`): the session id is the one they give, and an
    /// approval asked for is recorded.
    /// In chat mode only running out of usage counts (`[chat].hooks`): the rest comes over the protocol.
    fn poll_hooks(&mut self) {
        let chats = self.chats.keys().filter(|key| self.plugin_of(**key).is_ok_and(|p| p.chat_hooks()));
        let keys: Vec<AgentKey> = self.sessions.keys().chain(chats).copied().collect();
        for key in keys {
            let events = duolo_core::hook::take_events(&self.hook_dir(key));
            if events.is_empty() {
                continue;
            }
            let Ok(plugin) = self.plugin_of(key) else { continue };
            let found: Vec<HookEvent> = events.iter().filter_map(|e| plugin.hook_event(e)).collect();
            let plugin = plugin.clone();
            let chat = self.chats.contains_key(&key);
            for event in found {
                if !matches!(event, HookEvent::Session(_)) {
                    self.fresh_starts.remove(&key);
                }
                match event {
                    HookEvent::Failed { error, session } => {
                        // A waiting process may already have recovered later in this batch. Discard the rest
                        // only after a restart, when the events belong to the old process.
                        if self.agent_failed(key, &error, &session) && !self.accounts.limits.waiting_for_usage(key) {
                            break;
                        }
                    }
                    HookEvent::TurnFailed { model } => self.turn_failed(key, model),
                    HookEvent::UsageBack { session } => self.goes_on_itself(key, &session),
                    HookEvent::Answered => self.sign_in_works(key),
                    _ if chat => {}
                    HookEvent::Session(id) => self.set_session(key, id),
                    HookEvent::Approval { tool, target } => {
                        self.record(key.task, EventKind::Approval { agent: key.agent, tool, target });
                    }
                    HookEvent::TurnStarted | HookEvent::TurnOver => {
                        if event == HookEvent::TurnOver {
                            self.sign_in_works(key);
                        }
                        if let Some(session) = self.sessions.get(&key) {
                            session.set_turn_over(event == HookEvent::TurnOver);
                        }
                    }
                    HookEvent::ToolStarted { id, tool, input } => {
                        if plugin.ask().is_some_and(|ask| ask.tools.contains(&tool)) {
                            // Some agents omit call ids. Even then a new call needs its own prompt sequence.
                            self.live.typing.remove(&key);
                            self.live.forms.remove(&key);
                            self.live.prompt.remove(&key);
                            if let Some(questions) = plugin.form(&tool, &input) {
                                self.live.forms.insert(key, HookForm { id, tool, questions, manual: false });
                            }
                        }
                    }
                    HookEvent::ToolEnded { id, tool } => {
                        // The id when the agent gives one; otherwise the tool.
                        let done =
                            self.live.forms.get(&key).is_some_and(|f| f.tool == tool && (id.is_empty() || f.id == id));
                        if done {
                            self.live.forms.remove(&key);
                            self.live.typing.remove(&key);
                        }
                    }
                }
            }
        }
    }

    /// The next Duolo doesn't hear of an open form again: its hook event is read only once.
    fn keep_forms(&self) {
        for (key, session) in &self.sessions {
            let form = self.live.forms.get(key).map(|form| {
                // Partly answered: from the first row on, the rest would answer something else.
                let manual = form.manual || self.live.typing.contains_key(key);
                serde_json::to_value(HookForm { manual, ..form.clone() }).unwrap_or_default()
            });
            session.keep_note(FORM_NOTE, form.unwrap_or_default());
        }
    }

    /// The form an agent left running was asking when the Duolo before went.
    pub(crate) fn restore_form(&mut self, key: AgentKey) {
        let kept = self.sessions.get(&key).map(|session| session.kept_note(FORM_NOTE)).unwrap_or_default();
        if let Ok(form) = serde_json::from_value(kept) {
            self.live.forms.insert(key, form);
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
        let Some(mine) = self.state.task(task).map(|t| folder(t.folder())) else { return };
        for (key, watch) in &self.live.watchers {
            let same = key.task == task || self.state.task(key.task).is_some_and(|t| folder(t.folder()) == mine);
            if same {
                watch.set_others(folder_sessions(&self.state, *key).map(str::to_string).collect());
            }
        }
    }

    /// 状态变化、等你选的提示，以及 Agent 准备好之后补发排队的消息。
    fn poll_agent_states(&mut self) {
        self.tell_failed_exits();
        let keys: Vec<AgentKey> = self.sessions.keys().chain(self.chats.keys()).copied().collect();
        for key in keys {
            let status = self.agent_status(key);
            let code = status.code();
            if let AgentStatus::Exited(exit) = status {
                self.note_exit(key, exit);
            }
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
                            questions: prompt.questions,
                        };
                        let seq = self.record(key.task, kind);
                        self.live.prompt.insert(key, OpenPrompt { id, seq, keys, options });
                    }
                }
            } else {
                // A form offered and gone from its screen, not by Duolo's keys: answered or stopped there.
                let offered = self.live.prompt.remove(&key).is_some_and(|p| p.id.starts_with("form:"));
                if offered || self.live.forms.get(&key).is_some_and(|form| form.manual) {
                    self.live.forms.remove(&key);
                }
            }
            if status == AgentStatus::Idle && self.can_take_message(key) {
                self.live.settled.insert(key);
                // A quiet shell can still be starting. Only prefill once it accepts input, without Enter.
                if let Some(text) = self.live.typed.remove(&key) {
                    let _ = self.paste(key, &text, false);
                }
            } else if matches!(status, AgentStatus::Exited(_)) {
                self.live.typed.remove(&key);
            }
            // Also while it works, for a terminal agent declared to keep a message typed mid-turn: a queued one need
            // not wait for the whole turn to end.
            let takes = status == AgentStatus::Idle || self.takes_messages_now(key, status);
            if takes && self.has_pending(key) && self.accepts_message(key) {
                let _ = self.deliver_pending(key);
            }
        }
    }

    /// Whether messages wait in Duolo's queue to go to `key`. Those held since the user stopped it don't.
    pub(crate) fn has_pending(&self, key: AgentKey) -> bool {
        self.live.pending.get(&key).is_some_and(|q| q.iter().any(|m| !m.held))
    }

    /// The user goes on: what was held when they stopped `key` ([`Engine::interrupt`]) goes now.
    fn release_held(&mut self, key: AgentKey) {
        self.live.pending.get_mut(&key).into_iter().flatten().for_each(|m| m.held = false);
        if let Some(chat) = self.chats.get(&key) {
            chat.release();
        }
    }

    /// Delivers queued terminal messages for `key` (one at a time when submits are watched). Keeps any failed
    /// message at the front of the queue and returns the error.
    fn deliver_pending(&mut self, key: AgentKey) -> Result<()> {
        if self.watches_submits(key) {
            // One at a time: the next once this one is known to be sent (see `accepts_message`).
            let next = self.live.pending.get_mut(&key).and_then(|q| {
                let at = q.iter().position(|m| !m.held)?;
                Some(q.remove(at))
            });
            if self.live.pending.get(&key).is_some_and(Vec::is_empty) {
                self.live.pending.remove(&key);
            }
            if let Some(message) = next {
                if let Err(err) = self.type_message(key, &message) {
                    // Kept for the next look; nothing changed, so the poller backs off rather than retrying at once.
                    self.live.pending.entry(key).or_default().insert(0, message);
                    return Err(err);
                }
                self.changes.raise();
            }
        } else if let Some(queued) = self.live.pending.remove(&key) {
            let (held, queued): (Vec<Outgoing>, Vec<Outgoing>) = queued.into_iter().partition(|m| m.held);
            if !held.is_empty() {
                self.live.pending.insert(key, held);
            }
            let mut iter = queued.into_iter();
            while let Some(message) = iter.next() {
                if let Err(err) = self.type_message(key, &message) {
                    let mut remaining = self.live.pending.remove(&key).unwrap_or_default();
                    remaining.push(message);
                    remaining.extend(iter);
                    self.live.pending.insert(key, remaining);
                    return Err(err);
                }
            }
            self.changes.raise();
        }
        Ok(())
    }

    /// How many of the user's messages are queued in Duolo waiting to be delivered to `key` (not Duolo's own, see
    /// [`LiveState::own_queued`]).
    pub fn queued_messages(&self, key: AgentKey) -> usize {
        self.live.pending.get(&key).map_or(0, |q| q.iter().filter(|m| !self.is_own(m)).count())
    }

    /// Some of them were held when the user stopped the agent in chat mode, before it moved to the terminal: they
    /// don't go by themselves ([`Engine::flush_queued`] sends them).
    pub fn queued_held(&self, key: AgentKey) -> bool {
        self.live.pending.get(&key).is_some_and(|q| q.iter().any(|m| m.held))
    }

    fn is_own(&self, message: &Outgoing) -> bool {
        message.delivery.is_some_and(|d| self.live.own_queued.contains(&d))
    }

    /// Whether the user knows of `message` to `key`: not one Duolo sends on its own (notes, what it tells the bot).
    fn is_users(&self, key: AgentKey, message: &Outgoing) -> bool {
        !self.is_own(message) && !self.is_notice(key.task, &message.text)
    }

    /// The user's messages an agent in chat mode has not read yet, in the order they go, in the user's own words
    /// (not as the prompt hooks changed them): shown in the chat, where the user can take them back or have them read
    /// now.
    pub fn waiting_messages(&self, key: AgentKey) -> Vec<duolo_chat::Waiting> {
        if self.surface_of(key) != duolo_core::Surface::Chat {
            return Vec::new();
        }
        self.unread_messages(key).into_iter().map(|(waiting, _)| waiting).collect()
    }

    /// [`Engine::waiting_messages`] in either surface, each with what the prompt hooks made of it.
    pub(crate) fn unread_messages(
        &self,
        key: AgentKey,
    ) -> Vec<(duolo_chat::Waiting, Option<duolo_core::PromptTransform>)> {
        let in_chat = self.chats.get(&key).map(duolo_chat::Chat::waiting).unwrap_or_default();
        // Kept here until the chat has its session (see `Engine::chat_ready`).
        let kept = self.live.pending.get(&key).into_iter().flatten().cloned();
        let kept = kept.map(|message| duolo_chat::Waiting { message, removable: true, movable: true });
        let waiting = in_chat.into_iter().chain(kept).filter(|w| self.is_users(key, &w.message));
        let mut rewrites: Vec<_> = self.live.rewrites.get(&key).into_iter().flatten().collect();
        waiting
            .map(|mut waiting| {
                // Each rewrite is one message's, in order: two that became the same words may have been different ones.
                let at = rewrites.iter().position(|(_, t)| t.sent.trim() == waiting.message.text.trim());
                let rewrite = at.map(|at| rewrites.remove(at).clone());
                let transform = rewrite.map(|(original, transform)| {
                    waiting.message.text = original;
                    transform
                });
                (waiting, transform)
            })
            .collect()
    }

    /// Whether message `delivery` to `key` has review findings riding on it, or is the start's prompt.
    pub(crate) fn rides_or_starts(&self, key: AgentKey, delivery: Option<u64>) -> bool {
        delivery.is_some()
            && (self.live.start_prompt.get(&key).copied() == delivery
                || self.live.pending_findings.get(&key).is_some_and(|l| l.iter().any(|p| Some(p.delivery) == delivery)))
    }

    /// Takes the user's waiting message `id` ([`Engine::waiting_messages`]) back. None when it is not waiting any
    /// more. When the agent has it already, it says later whether it gave it back (don't wait with the lock held).
    pub(crate) fn withdraw_message(&mut self, key: AgentKey, id: u64) -> Option<duolo_chat::Withdrawal> {
        if self.live.own_queued.contains(&id) {
            return None;
        }
        let kept = self.live.pending.get_mut(&key).and_then(|queue| {
            let at = queue.iter().position(|m| m.delivery == Some(id))?;
            Some(queue.remove(at))
        });
        if self.live.pending.get(&key).is_some_and(Vec::is_empty) {
            self.live.pending.remove(&key);
        }
        let withdrawal = match kept {
            Some(message) => duolo_chat::Withdrawal::Done(message),
            None => self.chats.get(&key)?.withdraw(id)?,
        };
        if let duolo_chat::Withdrawal::Done(message) = &withdrawal {
            self.will_not_go(key, std::slice::from_ref(message));
        }
        self.changes.raise();
        Some(withdrawal)
    }

    /// The agent hasn't said whether it gave message `id` back, and nobody waits for that any longer: the message
    /// waits like before. False when the agent has said so meanwhile.
    pub(crate) fn keep_message(&mut self, key: AgentKey, id: u64) -> bool {
        self.changes.raise();
        self.chats.get(&key).is_some_and(|chat| chat.keep(id))
    }

    /// The `dropped` messages will not be sent: what was kept for when they go is forgotten.
    pub(crate) fn will_not_go(&mut self, key: AgentKey, dropped: &[Outgoing]) {
        self.forget_rewrites(key, dropped);
        self.drop_findings_of(key, dropped);
    }

    /// Stops what the agent does in chat mode so that it reads the user's waiting message `id` now; the others held
    /// stay held. One that is not waiting any more is being read already.
    pub fn send_waiting_now(&mut self, key: AgentKey, id: u64) -> Result<()> {
        self.require_task_plugin(key.task)?;
        let chat = self.chats.get_mut(&key).ok_or(UserError::AgentNotRunning)?;
        if chat.is_closed() || matches!(chat.status(), duolo_chat::Status::Exited { .. }) {
            return Err(UserError::AgentNotRunning.into());
        }
        // Kept here while the chat starts: the first to go once it is ready, after Duolo's own.
        let own = &self.live.own_queued;
        let kept = self.live.pending.get_mut(&key).is_some_and(|queue| {
            let Some(at) = queue.iter().position(|m| m.delivery == Some(id)) else { return false };
            let mut message = queue.remove(at);
            message.held = false;
            let first = queue.iter().position(|m| m.delivery.is_none_or(|d| !own.contains(&d)));
            queue.insert(first.unwrap_or(queue.len()), message);
            true
        });
        if kept || self.chats.get(&key).is_some_and(|chat| chat.send_now(id)) {
            self.note_turn(key);
            self.user_took_over(key);
        }
        self.changes.raise();
        Ok(())
    }

    /// Whether the terminal input box may hold something Duolo didn't send (the next message goes after it).
    pub fn input_held(&self, key: AgentKey) -> bool {
        self.live.held.contains_key(&key)
    }

    /// What the terminal input box may hold and Duolo didn't send, by a number of its own: the same while more is typed
    /// into it, another one once it was sent, cleared or lost with its process.
    pub fn input_held_id(&self, key: AgentKey) -> Option<u64> {
        self.live.held.get(&key).map(|held| held.id)
    }

    /// From the clock, so that a number seen before Duolo started again isn't given to another draft.
    fn next_held(&mut self) -> u64 {
        self.live.last_held = crate::events::now_millis().max(self.live.last_held + 1);
        self.live.last_held
    }

    /// Whether review round `round`'s finding `item` is currently queued or in flight waiting to be delivered/saved:
    /// here, or by the desktop as saved ([`duolo_core::Finding::queued`], for another process). The process that
    /// saves the marks ([`LiveState::marked`]) goes by its own queues only: its saved marks may lag behind them.
    pub fn is_finding_queued(&self, task: TaskId, round: u32, item: u32) -> bool {
        let round = round.max(1);
        let saved = self.live.marked.is_none()
            && self.state.task(task).is_some_and(|t| {
                t.review
                    .iter()
                    .chain(&t.earlier_reviews)
                    .any(|r| r.round.max(1) == round && r.findings.iter().any(|f| f.id == item && f.queued))
            });
        saved
            || self
                .live
                .pending_findings
                .iter()
                .filter(|(k, _)| k.task == task)
                .flat_map(|(_, list)| list)
                .any(|pf| pf.round.max(1) == round && pf.items.contains(&item))
            || self
                .live
                .unsaved_findings
                .iter()
                .any(|(t, r, items)| *t == task && (*r).max(1) == round && items.contains(&item))
    }

    /// The findings of `task` currently queued or awaiting delivery/persistence, by review round: here, or by the
    /// desktop as saved (see [`Engine::is_finding_queued`]).
    pub(crate) fn queued_findings(&self, task: TaskId) -> HashMap<u32, HashSet<u32>> {
        let mut queued = self.queued_here(task);
        let saved = self.state.task(task).filter(|_| self.live.marked.is_none());
        for review in saved.into_iter().flat_map(|t| t.review.iter().chain(&t.earlier_reviews)) {
            let items = review.findings.iter().filter(|f| f.queued).map(|f| f.id);
            queued.entry(review.round.max(1)).or_default().extend(items);
        }
        queued.retain(|_, items| !items.is_empty());
        queued
    }

    /// [`Engine::queued_findings`] of this process only.
    fn queued_here(&self, task: TaskId) -> HashMap<u32, HashSet<u32>> {
        let mut queued: HashMap<u32, HashSet<u32>> = HashMap::new();
        let entries = self.live.pending_findings.iter().filter(|(k, _)| k.task == task).flat_map(|(_, list)| list);
        for pf in entries {
            queued.entry(pf.round.max(1)).or_default().extend(pf.items.iter().copied());
        }
        for (_, round, items) in self.live.unsaved_findings.iter().filter(|(t, _, _)| *t == task) {
            queued.entry((*round).max(1)).or_default().extend(items.iter().copied());
        }
        queued
    }

    /// A new number for a message whose delivery is followed ([`Outgoing::delivery`]).
    pub(crate) fn new_delivery(&mut self) -> u64 {
        self.live.next_delivery += 1;
        self.live.next_delivery
    }

    /// The findings riding on message `delivery` to `key` move on to `to` (pasted, or handed to the chat).
    pub(crate) fn mark_findings_in_flight(&mut self, key: AgentKey, delivery: Option<u64>, to: FindingsDelivery) {
        let Some(delivery) = delivery else { return };
        if let Some(pf) =
            self.live.pending_findings.get_mut(&key).and_then(|l| l.iter_mut().find(|p| p.delivery == delivery))
        {
            pf.state = to;
        }
    }

    /// Message `delivery` went to `key`: the findings riding on it are saved as sent.
    pub(crate) fn confirm_findings(&mut self, key: AgentKey, delivery: Option<u64>) {
        for pf in self.take_findings(key, delivery) {
            self.persist_findings_sent(key.task, pf.round, pf.items);
        }
    }

    /// Message `delivery` to `key` will not go: the findings riding on it can be handed back again.
    fn drop_findings(&mut self, key: AgentKey, delivery: Option<u64>) {
        if !self.take_findings(key, delivery).is_empty() {
            self.changes.raise();
        }
    }

    /// The findings riding on message `delivery` (more than one hand-back may ride on a start's prompt).
    fn take_findings(&mut self, key: AgentKey, delivery: Option<u64>) -> Vec<PendingFindings> {
        let (Some(delivery), Some(list)) = (delivery, self.live.pending_findings.get_mut(&key)) else { return vec![] };
        let (taken, kept): (Vec<_>, Vec<_>) = std::mem::take(list).into_iter().partition(|pf| pf.delivery == delivery);
        if kept.is_empty() {
            self.live.pending_findings.remove(&key);
        } else {
            *list = kept;
        }
        taken
    }

    /// What became of the prompt `key`'s start gives it to send ([`LiveState::start_prompt`]), with the findings
    /// riding on it (they stay with it across a start that failed or a process replaced before it went): it goes
    /// `Later` (pasted once ready, or a chat's first message), under the number returned; it was `Given` with the
    /// start itself (on the command line); or there is `None` (a session picked up again).
    pub(crate) fn start_prompt_goes(&mut self, key: AgentKey, how: StartPrompt) -> Option<u64> {
        let current = self.live.start_prompt.get(&key).copied();
        match how {
            StartPrompt::Later(state) => {
                let id = match current {
                    Some(id) => id,
                    None => self.new_delivery(),
                };
                self.live.start_prompt.insert(key, id);
                // Duolo's own wherever it waits (in a chat, or carried back here): not the user's to cancel.
                self.live.own_queued.insert(id);
                for pf in self.live.pending_findings.get_mut(&key).into_iter().flatten() {
                    if pf.delivery == id {
                        pf.state = state;
                    }
                }
                Some(id)
            }
            StartPrompt::Given => {
                self.live.start_prompt.remove(&key);
                // A copy taken off the process before (carried back to the queue) does not go a second time.
                if let Some(id) = current {
                    self.drop_delivery(key, id);
                }
                self.confirm_findings(key, current);
                None
            }
            StartPrompt::None => {
                self.live.start_prompt.remove(&key);
                // Still waiting in the queue (taken off a process replaced before it went): they go with it.
                let waits = self
                    .live
                    .pending
                    .get(&key)
                    .is_some_and(|q| q.iter().any(|m| m.delivery.is_some() && m.delivery == current));
                if !waits {
                    self.drop_findings(key, current);
                }
                None
            }
        }
    }

    /// The `dropped` messages will not go: the findings riding on them can be handed back again.
    fn drop_findings_of(&mut self, key: AgentKey, dropped: &[Outgoing]) {
        for message in dropped {
            self.drop_findings(key, message.delivery);
        }
    }

    /// Persists `sent_at` for delivered findings; on storage error keeps them in `unsaved_findings` to retry on poll.
    fn persist_findings_sent(&mut self, task: TaskId, round: u32, items: Vec<u32>) {
        if items.is_empty() {
            return;
        }
        if let Err(err) = self.mark_findings_delivered(task, round, &items) {
            eprintln!("cannot save sent review findings for task {task}: {err:#}");
            duolo_core::errors::failed("review.save", &err);
            self.live.unsaved_findings.push((task, round, items));
        }
    }

    /// Retries persisting any delivered findings whose earlier store write failed.
    fn retry_unsaved_findings(&mut self) {
        if self.live.unsaved_findings.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.live.unsaved_findings);
        for (task, round, items) in pending {
            if self.state.task(task).is_none() {
                continue;
            }
            if let Err(err) = self.mark_findings_delivered(task, round, &items) {
                eprintln!("still cannot save sent review findings for task {task}: {err:#}");
                duolo_core::errors::failed("review.save", &err);
                self.live.unsaved_findings.push((task, round, items));
            }
        }
    }

    /// Tracks review findings handed to a freshly switched fixer as its request: they ride on the prompt its start
    /// gives it to send (queued to paste, or a chat's first message, followed from the start: a chat that fails its
    /// handshake has not sent it), or on a queued note carrying `request` (a session picked up again). One that
    /// failed to `start` gets its request when started again: they wait for that start's prompt. A prompt given
    /// with the start itself (on the command line) went with it.
    pub(crate) fn track_or_mark_findings(
        &mut self,
        key: AgentKey,
        task: TaskId,
        round: u32,
        items: &[u32],
        request: &str,
        started: bool,
    ) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let start = self.live.start_prompt.get(&key).copied();
        let queued = start
            .is_some_and(|id| self.live.pending.get(&key).is_some_and(|q| q.iter().any(|m| m.delivery == Some(id))));
        let tracked = match start {
            Some(id) if queued => Some((id, FindingsDelivery::Queued)),
            Some(id) if started && self.chats.contains_key(&key) => Some((id, FindingsDelivery::InChat)),
            // Waiting for the start that gives it.
            Some(id) if !started => Some((id, FindingsDelivery::Queued)),
            _ => None,
        };
        let tracked = tracked.or_else(|| {
            let fresh = self.live.next_delivery + 1;
            let note = self.live.pending.get_mut(&key)?.iter_mut().find(|m| m.text.contains(request))?;
            let id = *note.delivery.get_or_insert(fresh);
            if id == fresh {
                self.live.next_delivery = fresh;
            }
            Some((id, FindingsDelivery::Queued))
        });
        let tracked = match tracked {
            Some(tracked) => Some(tracked),
            None if !started => {
                let id = self.new_delivery();
                self.live.start_prompt.insert(key, id);
                Some((id, FindingsDelivery::Queued))
            }
            None => None,
        };
        let Some((delivery, state)) = tracked else { return self.mark_findings_sent(task, round, items) };
        self.live.pending_findings.entry(key).or_default().push(PendingFindings {
            round,
            items: items.to_vec(),
            delivery,
            state,
        });
        self.changes.raise();
        Ok(())
    }

    /// Removes recorded prompt rewrites for queued messages that were discarded without being sent.
    fn forget_rewrites(&mut self, key: AgentKey, dropped: &[Outgoing]) {
        let Some(queue) = self.live.rewrites.get_mut(&key) else { return };
        for msg in dropped {
            if let Some(pos) = queue.iter().rposition(|(_, t)| t.sent == msg.text) {
                queue.remove(pos);
            }
        }
        if queue.is_empty() {
            self.live.rewrites.remove(&key);
        }
    }

    /// Releases the input-box hold for `key` and sends queued messages now when the agent can take them.
    /// Duolo's own message still in the box (its Enter never pressed) goes first: its Enter is pressed again the
    /// way it was due ([`Engine::poll_submits`], which still never answers a dialog), and the queue follows.
    pub fn flush_queued(&mut self, key: AgentKey) -> Result<()> {
        self.require_task_plugin(key.task)?;
        self.release_held(key);
        if let Some(held) = self.live.held.remove(&key) {
            match held.unsent {
                Some(message) if held.process.is_some() && held.process == self.session_id(key) => {
                    let retry = self.plugin_of(key).ok().and_then(|p| p.keys().submit_retry);
                    let working = self.sessions.get(&key).map_or(0, Session::working_reports);
                    let mut submit = Submitting::new(message, retry, Duration::from_millis(1), held.process, working);
                    submit.written = Some(Instant::now());
                    self.live.submitting.insert(key, submit);
                    self.changes.raise();
                    return Ok(());
                }
                // Typed into a process that is gone: it did not go.
                Some(message) => self.drop_findings(key, message.delivery),
                None => {}
            }
        }
        if self.sessions.get_mut(&key).is_some_and(|s| s.poll_exit().is_none())
            && self.live.pending.contains_key(&key)
            && {
                let status = self.agent_status(key);
                status == AgentStatus::Idle || self.takes_messages_now(key, status)
            }
            && self.accepts_message(key)
        {
            self.deliver_pending(key)?;
        }
        self.changes.raise();
        Ok(())
    }

    /// Discards queued messages waiting to be delivered to `key`, their pending review-finding markers, and their
    /// recorded prompt rewrites.
    /// Duolo's own (the start's prompt, notes) stay: the agent needs them.
    pub fn clear_queued(&mut self, key: AgentKey) -> Result<()> {
        if let Some(queue) = self.live.pending.remove(&key) {
            let (own, dropped): (Vec<Outgoing>, Vec<Outgoing>) = queue.into_iter().partition(|m| self.is_own(m));
            if !own.is_empty() {
                self.live.pending.insert(key, own);
            }
            self.forget_rewrites(key, &dropped);
            self.drop_findings_of(key, &dropped);
        }
        self.changes.raise();
        Ok(())
    }

    /// Hands the working reports `key`'s terminal made since last time to the Enters waiting for them ([`Turns`]).
    fn sync_turns(&mut self, key: AgentKey) {
        let process = self.session_id(key);
        let Some(reports) = self.sessions.get(&key).map(Session::working_reports) else {
            self.live.enters.remove(&key);
            return;
        };
        let turns = self.live.enters.entry(key).or_default();
        if turns.process != process {
            *turns = Turns { process, seen: reports, next: turns.next, ..Turns::default() };
        }
        while turns.seen < reports {
            turns.seen += 1;
            // A report no Enter waited for is a turn of its own: nobody's.
            if let Some((claim, _)) = turns.waiting.pop_front() {
                if turns.answered.len() >= 64 {
                    turns.answered.pop_front();
                }
                turns.answered.push_back(claim);
            }
        }
        // An Enter that started nothing for this long no longer waits: it would take another turn for its own.
        while turns.waiting.front().is_some_and(|(_, at)| at.elapsed() >= TURN_CLAIM_EXPIRY) {
            turns.waiting.pop_front();
        }
    }

    /// An Enter went into `key`'s idle terminal: the next working report no earlier Enter waits for is its turn
    /// ([`Turns`]). Its number, for an agent that reports its state (only then is the report known).
    pub(crate) fn note_terminal_submit(&mut self, key: AgentKey) -> Option<u64> {
        self.sessions.get(&key).filter(|s| s.reported().is_some_and(|r| r != Reported::Working))?;
        self.sync_turns(key);
        let turns = self.live.enters.get_mut(&key)?;
        turns.next += 1;
        turns.waiting.push_back((turns.next, Instant::now()));
        Some(turns.next)
    }

    /// The working report answering Enter `claim` came.
    fn turn_claimed(&mut self, key: AgentKey, claim: Option<u64>) -> bool {
        self.sync_turns(key);
        let Some(claim) = claim else { return false };
        self.live.enters.get(&key).is_some_and(|t| t.answered.contains(&claim))
    }

    /// An Enter went into `key`'s terminal less than `within` ago and the agent has not started the turn it asked for.
    fn awaits_working(&mut self, key: AgentKey, within: Duration) -> bool {
        self.sync_turns(key);
        self.live.enters.get(&key).is_some_and(|t| t.waiting.back().is_some_and(|(_, at)| at.elapsed() < within))
    }

    /// The user typed or pasted into an agent's terminal (every way in: the desktop, the terminal UI, voice that
    /// only types). Editing the input box takes it over: an Enter Duolo was still to press is not pressed, and
    /// queued messages wait until the user sends or clears what is there ([`Held`]). Keys that answer a choice
    /// the agent waits on, and the terminal's own answers to the agent, are not editing.
    pub(crate) fn user_typed(&mut self, key: AgentKey, bytes: &[u8]) {
        self.user_typed_with(key, bytes, false);
    }

    /// [`Engine::user_typed`] where `from_scroll` is true when bytes were generated by a mouse wheel scroll in the
    /// terminal (only then are Up/Down arrows treated as non-editing in an alternate screen without mouse tracking).
    pub(crate) fn user_typed_with(&mut self, key: AgentKey, bytes: &[u8], from_scroll: bool) {
        let newline = self.plugin_of(key).map(|p| p.keys().newline.clone()).unwrap_or_default();
        let arrows_scroll = from_scroll && self.sessions.get(&key).is_some_and(Session::scrolls_with_arrows);
        let keys = keystrokes(bytes, newline.as_bytes(), arrows_scroll);
        let in_menu = self.key_in_menu(key, bytes);
        let moves = matches!(bytes, b"\x1b" | b"\x1b[A" | b"\x1b[B" | b"\x1bOA" | b"\x1bOB");
        if let Some(switch) = self.live.switched.get_mut(&key).filter(|_| keys != Keystrokes::Other || moves) {
            switch.asks = false;
        }
        if keys != Keystrokes::Other || matches!(bytes, b"\x1b" | b"\x1b[C" | b"\x1b[D" | b"\x1bOC" | b"\x1bOD") {
            self.leave_form_to_user(key);
        }
        // Typed into its terminal: the user took it over, it no longer goes on by itself after a usage limit.
        if keys != Keystrokes::Other {
            self.user_took_over(key);
        }
        // Its keys don't go to the input box.
        if in_menu {
            return;
        }
        if keys == Keystrokes::Other || self.agent_status(key) == AgentStatus::NeedsInput {
            return;
        }
        let cancelled_submit = self.live.submitting.remove(&key);
        match keys {
            Keystrokes::Edit => {
                let process = self.session_id(key);
                // Typing more into a box already held keeps what that hold knew: Duolo's own message still there
                // and the working count it went by.
                let prior = self.live.held.remove(&key);
                let newly_held = prior.is_none();
                let prior = prior.filter(|h| h.process == process);
                // Typed over: what the box holds is the user's now, an earlier Enter's report doesn't say it went.
                let id = prior.as_ref().map(|h| h.id);
                let id = id.unwrap_or_else(|| self.next_held());
                let unsent =
                    cancelled_submit.filter(|s| s.delay.is_some()).map(|s| s.message).or(prior.and_then(|h| h.unsent));
                self.live.held.insert(key, Held { id, process, claim: None, unsent, typed: Some(Instant::now()) });
                if newly_held {
                    eprintln!("task {} agent {}: input box held by the user's typing", key.task, key.agent);
                }
            }
            Keystrokes::Send => {
                let held = self.live.held.remove(&key);
                if held.is_some() {
                    eprintln!("task {} agent {}: input box released by Enter", key.task, key.agent);
                }
                if let Some(msg) = cancelled_submit
                    .filter(|s| s.delay.is_some())
                    .map(|s| s.message)
                    .or_else(|| held.and_then(|h| h.unsent))
                {
                    self.confirm_findings(key, msg.delivery);
                }
                self.note_terminal_submit(key);
                if self.live.pending.contains_key(&key) {
                    self.changes.raise();
                }
            }
            Keystrokes::Clear => {
                let held = self.live.held.remove(&key);
                if held.is_some() {
                    eprintln!("task {} agent {}: input box released by Ctrl+C", key.task, key.agent);
                }
                if let Some(msg) = cancelled_submit
                    .filter(|s| s.delay.is_some())
                    .map(|s| s.message)
                    .or_else(|| held.and_then(|h| h.unsent))
                {
                    self.drop_findings(key, msg.delivery);
                }
                if self.live.pending.contains_key(&key) {
                    self.changes.raise();
                }
            }
            Keystrokes::Other => {}
        }
    }

    /// Duolo's message is in the input box and its Enter could not be confirmed: left to the user.
    fn hold_mine(&mut self, key: AgentKey) {
        let Some(submit) = self.live.submitting.remove(&key) else { return };
        let unsent = submit.delay.is_some().then_some(submit.message);
        let id = self.next_held();
        let held = Held { id, process: submit.process, claim: submit.claim, unsent, typed: None };
        self.live.held.insert(key, held);
        if self.live.pending.contains_key(&key) {
            self.changes.raise();
        }
    }

    /// Restore the queue before releasing the old process. Its cleanup keeps the delivery records only for
    /// findings that are still in the queue, including when the replacement fails to start.
    /// Whether a turn cut short by a lost connection waited to go on in it ([`Engine::say_cut_short`]).
    pub(crate) fn preserve_unsent(&mut self, key: AgentKey) -> bool {
        let queued = self.take_unsent(key);
        if !queued.is_empty() {
            self.live.pending.insert(key, queued);
        }
        self.say_cut_short(key)
    }

    /// Duolo's message known not to be sent from this process (pasted, its Enter never pressed), taken off: it goes
    /// first to the process taking over. One whose Enter was pressed may have gone, so it is not sent twice.
    /// Review findings riding on the messages taken are queued again with them (see [`Engine::requeue_findings`]).
    pub(crate) fn take_unsent(&mut self, key: AgentKey) -> Vec<Outgoing> {
        self.drain_chat(key);
        let submitting = self.live.submitting.remove(&key).filter(|s| s.delay.is_some()).map(|s| s.message);
        let held = self.live.held.remove(&key).and_then(|h| h.unsent);
        let in_chat = self.chats.get(&key).map(duolo_chat::Chat::take_queued).unwrap_or_default();
        let pending = self.live.pending.remove(&key).unwrap_or_default();
        let taken: Vec<Outgoing> = submitting.or(held).into_iter().chain(in_chat).chain(pending).collect();
        self.requeue_findings(key, &taken);
        taken
    }

    /// `taken` were taken off `key` without going: the review findings riding on them wait again as queued, and so do
    /// those whose message still waits in Duolo's queue, and those riding on the start's prompt (the next start gives
    /// it again, see [`Engine::start_prompt_goes`]). Any other was not confirmed to go (a chat says so with
    /// `Update::Sent`, read before this) and is no longer waiting: it can be handed back again.
    fn requeue_findings(&mut self, key: AgentKey, taken: &[Outgoing]) {
        let Some(list) = self.live.pending_findings.remove(&key) else { return };
        let queued: HashSet<u64> =
            self.live.pending.get(&key).into_iter().flatten().chain(taken).filter_map(|m| m.delivery).collect();
        let start = self.live.start_prompt.get(&key).copied();
        let mut kept = Vec::new();
        for mut pf in list {
            if queued.contains(&pf.delivery) {
                pf.state = FindingsDelivery::Queued;
                kept.push(pf);
            } else if start == Some(pf.delivery) {
                kept.push(pf);
            }
        }
        if !kept.is_empty() {
            self.live.pending_findings.insert(key, kept);
        }
        self.changes.raise();
    }

    /// `key`'s chat is about to be dropped (stopped, or exited): what it said it sent counts as sent; anything else
    /// (still waiting in it, taken to run but not sent, its first message) did not go.
    pub(crate) fn release_chat(&mut self, key: AgentKey) {
        if !self.chats.contains_key(&key) {
            return;
        }
        self.drain_chat(key);
        let dropped = self.chats.get(&key).map(duolo_chat::Chat::take_queued).unwrap_or_default();
        self.say_cut_short(key);
        self.forget_rewrites(key, &dropped);
        self.drop_findings_of(key, &dropped);
        self.requeue_findings(key, &[]);
        // Its first message not sent: not that it never will be (it is the agent's request when started again), but
        // nothing will say so from here.
        self.start_prompt_goes(key, StartPrompt::None);
    }

    /// The user's own messages still waiting in `key`'s chat, which sends nothing more, wait in Duolo's queue for the
    /// next process. Those that carry review findings don't: the findings can be handed back again.
    fn keep_unread(&mut self, key: AgentKey) {
        self.drain_chat(key);
        let Some(chat) = self.chats.get(&key) else { return };
        let (dropped, kept): (Vec<Outgoing>, Vec<Outgoing>) =
            chat.take_queued().into_iter().partition(|m| self.rides_or_starts(key, m.delivery));
        self.forget_rewrites(key, &dropped);
        self.drop_findings_of(key, &dropped);
        if !kept.is_empty() {
            self.live.pending.entry(key).or_default().splice(0..0, kept);
        }
    }

    /// A chat about to be replaced by a new process (it exited, or the agent moves to the terminal): what still waited
    /// in it goes first to the new one, with the findings riding on it.
    pub(crate) fn carry_chat_queue(&mut self, key: AgentKey) {
        self.drain_chat(key);
        let Some(chat) = self.chats.get(&key) else { return };
        let carried = chat.take_queued();
        self.say_cut_short(key);
        self.requeue_findings(key, &carried);
        if !carried.is_empty() {
            let queue = self.live.pending.entry(key).or_default();
            queue.splice(0..0, carried);
        }
    }

    /// Saves which findings wait in this process's queues ([`duolo_core::Finding::queued`]), for other processes and
    /// phones, when that changed. The first time, marks left by an earlier run (its queues are gone) are cleared.
    /// Only the process that runs the agents polls: the command line never clears the desktop's marks.
    fn sync_queued_marks(&mut self) {
        let mut tasks: HashSet<TaskId> = self.live.pending_findings.keys().map(|k| k.task).collect();
        tasks.extend(self.live.unsaved_findings.iter().map(|(t, _, _)| *t));
        let wanted: HashMap<TaskId, HashMap<u32, HashSet<u32>>> =
            tasks.into_iter().map(|t| (t, self.queued_here(t))).collect();
        if self.live.marked.as_ref() == Some(&wanted) {
            return;
        }
        let first = self.live.marked.is_none();
        let previous = self.live.marked.clone().unwrap_or_default();
        let concerned = |id: TaskId| first || wanted.contains_key(&id) || previous.contains_key(&id);
        let wants = |task: TaskId, round: u32, item: u32| {
            wanted.get(&task).and_then(|w| w.get(&round.max(1))).is_some_and(|items| items.contains(&item))
        };
        let differs = self.state.tasks.iter().filter(|t| concerned(t.id)).any(|t| {
            t.review
                .iter()
                .chain(&t.earlier_reviews)
                .any(|r| r.findings.iter().any(|f| f.queued != wants(t.id, r.round, f.id)))
        });
        let result = match differs {
            false => Ok(()),
            true => self.update(|state| {
                for task in state.tasks.iter_mut().filter(|t| concerned(t.id)) {
                    let id = task.id;
                    for review in task.review.iter_mut().chain(task.earlier_reviews.iter_mut()) {
                        let round = review.round;
                        for f in review.findings.iter_mut() {
                            f.queued = wants(id, round, f.id);
                        }
                    }
                }
                Ok(())
            }),
        };
        match result {
            Ok(()) => self.live.marked = Some(wanted),
            Err(err) => {
                eprintln!("cannot save which review findings wait to be sent: {err:#}");
                duolo_core::errors::failed("review.save", &err);
            }
        }
    }

    /// Findings whose message is nowhere any more no longer wait: not queued, in a chat that is gone, or not in the
    /// input box waiting for an Enter. They can be handed back again.
    fn sweep_findings(&mut self) {
        let keys: Vec<AgentKey> = self.live.pending_findings.keys().copied().collect();
        for key in keys {
            // An exited chat stays until it is stopped or started again, but sends nothing more.
            if self.chats.get_mut(&key).is_some_and(|c| matches!(c.status(), duolo_chat::Status::Exited { .. })) {
                self.keep_unread(key);
                self.release_chat(key);
            }
            let chat = self.chats.contains_key(&key);
            let queued: HashSet<u64> =
                self.live.pending.get(&key).into_iter().flatten().filter_map(|m| m.delivery).collect();
            let in_box = self
                .live
                .submitting
                .get(&key)
                .filter(|s| s.delay.is_some())
                .map(|s| &s.message)
                .or_else(|| self.live.held.get(&key).and_then(|h| h.unsent.as_ref()))
                .and_then(|m| m.delivery);
            let start = self.live.start_prompt.get(&key).copied();
            let Some(list) = self.live.pending_findings.get_mut(&key) else { continue };
            let before = list.len();
            // On a start's prompt: waiting for that start (one that failed is started again).
            list.retain(|pf| {
                start == Some(pf.delivery)
                    || match pf.state {
                        FindingsDelivery::Queued => queued.contains(&pf.delivery),
                        FindingsDelivery::InChat => chat,
                        FindingsDelivery::AwaitingEnter => in_box == Some(pf.delivery),
                    }
            });
            let changed = list.len() != before;
            if list.is_empty() {
                self.live.pending_findings.remove(&key);
            }
            if changed {
                self.changes.raise();
            }
        }
    }

    /// Lets queued messages go again: the process changed or exited, or the report answering Duolo's own Enter came.
    fn poll_held(&mut self) {
        let keys: Vec<AgentKey> = self.live.held.keys().copied().collect();
        for key in keys {
            let process = self.session_id(key);
            let Some((claim, held_process)) = self.live.held.get(&key).map(|h| (h.claim, h.process)) else { continue };
            let went = self.turn_claimed(key, claim);
            let exited = self.sessions.get_mut(&key).is_some_and(|s| s.poll_exit().is_some());
            let current = process.is_some() && held_process == process && !exited;
            if !current || went {
                let unsent = self.live.held.remove(&key).and_then(|h| h.unsent).and_then(|m| m.delivery);
                match went {
                    true => self.confirm_findings(key, unsent),
                    false => self.drop_findings(key, unsent),
                }
                if self.live.pending.contains_key(&key) {
                    self.changes.raise();
                }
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
            let (retry, delay, written, sent, pressed, working, claim) =
                (submit.retry, submit.delay, submit.written, submit.sent, submit.pressed, submit.working, submit.claim);
            let exited = self.sessions.get_mut(&key).is_some_and(|s| s.poll_exit().is_some());
            let Some(session) = self.sessions.get(&key).filter(|_| current && !exited) else {
                // Restarted, stopped, replaced or exited: the message went with the old process.
                if let Some(removed) = self.live.submitting.remove(&key) {
                    if removed.delay.is_some() {
                        self.drop_findings(key, removed.message.delivery);
                    }
                }
                continue;
            };
            // Taken: the report answering its Enter came. One whose Enter could not be followed goes by any report
            // since; before its Enter is pressed, a report is an earlier turn's, not this message going.
            let unfollowed = claim.is_none() && delay.is_none() && session.working_reports() > working;
            let (reports, all_written) = (session.reported().is_some(), session.written());
            if unfollowed || self.turn_claimed(key, claim) {
                if let Some(removed) = self.live.submitting.remove(&key) {
                    if removed.delay.is_some() {
                        self.confirm_findings(key, removed.message.delivery);
                    }
                }
                continue;
            }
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
                let delivery = self.live.submitting.get(&key).and_then(|s| s.message.delivery);
                let entered = self.sessions.get_mut(&key).is_some_and(|s| s.write(b"\r").is_ok());
                let claim = if entered { self.note_terminal_submit(key) } else { None };
                if entered {
                    self.confirm_findings(key, delivery);
                }
                match self.live.submitting.get_mut(&key) {
                    Some(submit) if retry.is_some() => {
                        submit.delay = None;
                        submit.claim = claim;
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
        self.plugin_of(key).is_ok_and(|p| {
            p.keys().submit_retry.is_some() || crate::engine::submit_delay_ms(p.keys().submit_delay_ms) > 0
        })
    }

    /// Agent 现在等着用户选的提示，和区分它的标识：聊天模式下是它问的问题，终端里看画面。
    fn open_prompt(&self, key: AgentKey) -> Option<(String, Prompt)> {
        if let Some(chat) = self.chats.get(&key) {
            let ask = chat.ask()?;
            // A form is named by its first question: what a client that knows no forms shows.
            let (question, detail) = match ask.questions.first() {
                Some(first) => (first.question.clone(), String::new()),
                None => (ask.tool, ask.target),
            };
            let prompt = Prompt { question, detail, options: ask.options, keys: Vec::new(), questions: ask.questions };
            return Some((format!("ask:{}", ask.id), prompt));
        }
        if let Some(form) = self.live.forms.get(&key) {
            // Asked by its hook: offered once its screen takes keys; until then, nothing (its screen shows the form
            // coming, which is no prompt of its own).
            if form.manual || self.live.typing.contains_key(&key) {
                return None;
            }
            return self.form_on_screen(key).then(|| {
                let first = form.questions.first().map(|q| q.question.clone()).unwrap_or_default();
                let prompt = Prompt {
                    question: first,
                    detail: String::new(),
                    options: Vec::new(),
                    keys: Vec::new(),
                    questions: form.questions.clone(),
                };
                (format!("form:{}", form.id), prompt)
            });
        }
        self.prompt_on_screen(key)
    }

    /// The form its hook told of is on the agent's screen, taking keys.
    pub(crate) fn form_on_screen(&self, key: AgentKey) -> bool {
        if !self.live.forms.contains_key(&key) {
            return false;
        }
        let Ok(plugin) = self.plugin_of(key) else { return false };
        self.sessions.get(&key).is_some_and(|s| s.with_screen(|screen| plugin.form_ready(&screen.contents())))
    }

    /// Stop sending keys, and let the phone use the current screen if the tool still needs input.
    fn leave_form_to_user(&mut self, key: AgentKey) {
        if let Some(form) = self.live.forms.get_mut(&key) {
            form.manual = true;
            self.live.prompt.remove(&key);
        }
        // A menu's command that wasn't typed in full opens nothing.
        if self.live.typing.remove(&key).is_some_and(|t| !t.steps.is_empty()) {
            self.live.in_menu.remove(&key);
        }
    }

    /// Presses the next step of a form's answers when its time comes (see [`Typing`]).
    fn poll_typing(&mut self) {
        let keys: Vec<AgentKey> = self.live.typing.keys().copied().collect();
        for key in keys {
            let process = self.session_id(key);
            let Some(typing) = self.live.typing.get_mut(&key) else { continue };
            if process.is_none() || typing.process != process {
                self.live.typing.remove(&key);
                continue;
            }
            if Instant::now() < typing.next {
                continue;
            }
            // Give the final key one interval to close the selector before falling back to manual input.
            let Some(step) = typing.steps.pop_front() else {
                self.leave_form_to_user(key);
                continue;
            };
            typing.next = Instant::now() + typing.gap;
            let bytes = match step {
                duolo_agent::ask::Step::Keys(keys) => keys,
                // Pasted, so a selector's keys in it don't act; one line, as the selector takes it.
                duolo_agent::ask::Step::Text(text) => {
                    let line: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
                    format!("\u{1b}[200~{line}\u{1b}[201~")
                }
            };
            if self.sessions.get_mut(&key).is_none_or(|session| session.write(bytes.as_bytes()).is_err()) {
                self.leave_form_to_user(key);
            }
        }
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

    /// A terminal agent at work that keeps messages typed meanwhile ([`duolo_agent::Keys::takes_messages_while_working`]).
    /// Only once its input box has been ready (`settled`): output while it starts is not a turn, and a
    /// message typed then may go before the box (or bracketed paste) is there.
    fn takes_messages_now(&self, key: AgentKey, status: AgentStatus) -> bool {
        status == AgentStatus::Running
            && self.live.settled.contains(&key)
            && self.sessions.contains_key(&key)
            && self.plugin_of(key).is_ok_and(|p| p.keys().takes_messages_while_working)
    }

    /// A terminal agent at work that isn't declared to keep what is typed meanwhile
    /// ([`duolo_agent::Keys::takes_messages_while_working`]): a message typed now may be lost.
    fn drops_input_now(&mut self, key: AgentKey) -> bool {
        let status = self.agent_status(key);
        status == AgentStatus::Running && !self.takes_messages_now(key, status)
    }

    /// The user typed into the box within the last [`TYPING_PAUSE`].
    fn still_typing(held: &Held) -> bool {
        held.typed.is_some_and(|at| at.elapsed() < TYPING_PAUSE)
    }

    /// Why [`Engine::accepts_message`] says no, for the log: the first rule that holds the message back.
    fn hold_reason(&mut self, key: AgentKey) -> &'static str {
        if self.live.submitting.contains_key(&key) {
            "the previous message's Enter is not confirmed yet"
        } else if self.live.held.get(&key).is_some_and(Self::still_typing) {
            "the user is typing in the input box"
        } else if self.drops_input_now(key) {
            "the agent is at work and may drop what is typed meanwhile"
        } else if self.live.typing.contains_key(&key) || self.form_on_screen(key) {
            "a form is on screen"
        } else if self.awaits_working(key, AWAITING_WORKING_WINDOW) {
            "an Enter just went in"
        } else if self.is_switching(key) {
            "the model was just changed"
        } else if self.is_in_menu(key) {
            "the user is choosing in the agent's own menu"
        } else if self.sessions.get(&key).is_some_and(|s| s.reported() == Some(Reported::Working) && s.shows_dialog()) {
            "a dialog is on screen"
        } else if self.live.settled.contains(&key) {
            "the agent waits for the user"
        } else {
            "the agent is not ready for input"
        }
    }

    /// Whether a message can be typed now. While the agent starts, look closely ([`Engine::can_take_message`]);
    /// once it has drawn its input box, a numbered list on screen may just be something the user said, so only
    /// whether it waits for the user counts. What the user left in the input box doesn't hold a message back: it
    /// goes after it and the Enter sends both, as in Orca ([`Engine::take_over_input_box`]); only while they are
    /// still typing ([`TYPING_PAUSE`]) does it wait, so their sentence isn't sent half-written.
    fn accepts_message(&mut self, key: AgentKey) -> bool {
        #[cfg(test)]
        if self.live.closed.contains(&key) {
            return false;
        }
        // The last message is not known to be sent yet (its Enter is still due, or may need pressing again):
        // this one would take the Enter meant for it. Or the user is typing right now, or the agent is at work and
        // not declared to keep what is typed meanwhile (as Orca waits for it to be idle).
        if self.live.submitting.contains_key(&key)
            || self.live.held.get(&key).is_some_and(Self::still_typing)
            || self.drops_input_now(key)
            || self.live.typing.contains_key(&key)
            || self.form_on_screen(key)
        {
            return false;
        }
        // An Enter just went in and the agent has not said it works on it: a message typed now would have that
        // report taken for its own (its delayed Enter dropped, its findings marked sent).
        if self.awaits_working(key, AWAITING_WORKING_WINDOW) || self.is_switching(key) || self.is_in_menu(key) {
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

    /// The user pressed `bytes` in the agent's terminal, or a phone did: whether they go to the menu Duolo opened. Notes
    /// when they leave it, and that the task's choice of model is over once they chose there.
    fn key_in_menu(&mut self, key: AgentKey, bytes: &[u8]) -> bool {
        // Before its command is typed in full there is no menu: the keys go to the input box and stop it.
        if !self.is_in_menu(key) || self.live.typing.get(&key).is_some_and(|t| !t.steps.is_empty()) {
            return false;
        }
        let dismissed = matches!(bytes, b"\x1b" | [0x03]);
        let chosen = bytes.ends_with(b"\r")
            || is_kitty_enter(bytes)
            // A number chooses in a numbered list; elsewhere it is typed into a search field.
            || (matches!(bytes, [b'1'..=b'9']) && self.prompt_on_screen(key).is_some());
        // Where it lands isn't known: it chose if the menu is gone after it (see `poll_menus`).
        let clicked = bytes.starts_with(b"\x1b[<0;");
        let shown = self.own_menu(key);
        let Some(menu) = self.live.in_menu.get_mut(&key) else { return false };
        let open = menu.left.is_none() || shown.is_some();
        menu.used = Instant::now();
        if clicked && open {
            menu.left = Some(Instant::now());
            // Its release comes after it.
            menu.clicked.get_or_insert(shown);
            self.changes.raise();
        }
        if dismissed || chosen {
            menu.left = Some(Instant::now());
            self.changes.raise();
        }
        if open && chosen {
            self.drop_model_choice(key);
        }
        open
    }

    /// A click in the menu Duolo opened, once it had the time to act: with that menu still there it chose nothing.
    fn poll_menus(&mut self) {
        let settled =
            |menu: &InMenu| menu.clicked.is_some() && menu.left.is_some_and(|at| at.elapsed() >= SWITCH_SETTLES);
        let clicked: Vec<AgentKey> =
            self.live.in_menu.iter().filter(|(_, menu)| settled(menu)).map(|(key, _)| *key).collect();
        for key in clicked {
            let shown = self.own_menu(key);
            let Some(menu) = self.live.in_menu.get_mut(&key) else { continue };
            let before = menu.clicked.take().flatten();
            if shown.is_some() {
                menu.left = None;
            }
            if shown.is_none() || shown != before {
                self.drop_model_choice(key);
            }
        }
    }

    /// The menu Duolo opened may still be there, or another that followed it: an Enter would choose in it. Known by the
    /// user's keys; the screen is only asked about one that followed.
    fn is_in_menu(&self, key: AgentKey) -> bool {
        self.live.in_menu.get(&key).is_some_and(|menu| {
            let open = menu.left.is_none_or(|at| at.elapsed() < SWITCH_SETTLES || self.own_menu(key).is_some());
            menu.used.elapsed() < MENU_STAYS && Some(menu.process) == self.session_id(key) && open
        })
    }

    /// Which of the agent's own menus is on the screen, by a line declared for it.
    fn own_menu(&self, key: AgentKey) -> Option<usize> {
        let (session, plugin) = (self.sessions.get(&key)?, self.plugin_of(key).ok()?);
        session.with_screen(|screen| plugin.menu_on(&screen.contents()))
    }

    /// A command changing the model was typed a moment ago (see [`SWITCH_SETTLES`]), or another is about to be.
    fn is_switching(&self, key: AgentKey) -> bool {
        self.live.switched.get(&key).is_some_and(|s| s.at.elapsed() < SWITCH_SETTLES || !s.then.is_empty())
    }

    /// Whether [`Engine::type_switch`] can change the model now: like [`Engine::takes_command`], or right after another
    /// change.
    pub(crate) fn takes_switch(&mut self, key: AgentKey) -> bool {
        let after_another = !self.live.held.contains_key(&key)
            && self.live.switched.get(&key).is_some_and(|s| s.process == self.session_id(key));
        after_another || self.takes_command(key)
    }

    /// Types `commands`, which change the model, into the terminal: one at a time, each once the one before it has
    /// settled, as Orca does. One still waiting makes way for a newer one of its kind.
    pub(crate) fn type_switch(&mut self, key: AgentKey, commands: Vec<String>) -> Result<()> {
        let mut commands = commands.into_iter();
        if !self.live.switched.contains_key(&key) {
            let Some(first) = commands.next() else { return Ok(()) };
            self.type_command(key, &first)?;
            let (process, at) = (self.session_id(key), Instant::now());
            self.live.switched.insert(key, Switching { process, at, asks: true, then: Vec::new() });
        }
        let word = |command: &str| command.split(' ').next().unwrap_or_default().to_string();
        if let Some(switch) = self.live.switched.get_mut(&key) {
            for command in commands {
                switch.then.retain(|c| word(c) != word(&command));
                switch.then.push(command);
            }
        }
        self.changes.raise();
        Ok(())
    }

    /// Answers the agent's question whether to switch the model, as Orca does: the user already chose it in Duolo's
    /// menu, and that very dialog (`[models.switch].confirm`) has "Yes" chosen. Enter is pressed once, only right
    /// after the command, and not once the user pressed a key there. Then types what is left to type.
    fn poll_switches(&mut self) {
        let keys: Vec<AgentKey> = self.live.switched.keys().copied().collect();
        for key in keys {
            let Some(switch) = self.live.switched.get(&key) else { continue };
            let current = switch.process.is_some() && switch.process == self.session_id(key);
            let (waited, asks, more) = (switch.at.elapsed(), switch.asks, !switch.then.is_empty());
            let given_up = more && waited >= SWITCH_WAITS;
            if !current || given_up || (!more && waited >= SWITCH_ASKS) {
                if let Some(left) = self.live.switched.remove(&key).filter(|s| !s.then.is_empty()) {
                    eprintln!("task {} agent {}: not typed: {}", key.task, key.agent, left.then.join(", "));
                    // It never got there: the menu goes by what the agent says, and the same choice is typed again.
                    if current {
                        self.drop_model_choice(key);
                    }
                }
                continue;
            }
            let asked = asks
                && waited < SWITCH_ASKS
                && self.sessions.get(&key).zip(self.plugin_of(key).ok()).is_some_and(|(session, plugin)| {
                    plugin.asks_to_switch(&session.with_screen(|s| last_rows(&s.contents(), DIALOG_ROWS)))
                });
            if asked {
                if self.sessions.get_mut(&key).is_some_and(|s| s.write(b"\r").is_ok()) {
                    eprintln!("task {} agent {}: confirmed the model change", key.task, key.agent);
                    if let Some(switch) = self.live.switched.get_mut(&key) {
                        (switch.at, switch.asks) = (Instant::now(), false);
                    }
                }
            } else if more
                && waited >= SWITCH_SETTLES
                // What is in the input box, the user's or a message whose Enter is still due, would be sent with it.
                && !self.live.held.contains_key(&key)
                && !self.live.submitting.contains_key(&key)
                && !self.drops_input_now(key)
                && !self.waits_for_user(key)
            {
                let Some(next) = self.live.switched.get_mut(&key).map(|s| s.then.remove(0)) else { continue };
                if let Err(err) = self.type_command(key, &next) {
                    eprintln!("task {} agent {}: {next} not typed: {err:#}", key.task, key.agent);
                    self.live.switched.remove(&key);
                    self.drop_model_choice(key);
                }
                if let Some(switch) = self.live.switched.get_mut(&key) {
                    (switch.at, switch.asks) = (Instant::now(), true);
                }
            }
        }
    }

    /// Whether one of the agent's own commands can be typed into its terminal now. Unlike a message it neither waits
    /// in the queue (a menu would open long after the click) nor goes after what the user left in the input box: it
    /// would be sent as a part of that.
    pub(crate) fn takes_command(&mut self, key: AgentKey) -> bool {
        !self.has_pending(key) && !self.live.held.contains_key(&key) && self.accepts_message(key)
    }

    /// Types one of the agent's own commands (`/model …`) and enters it, for a choice the user made in Duolo's menu;
    /// see [`Engine::takes_command`]. Not a message: the conversation doesn't get it.
    pub(crate) fn type_command(&mut self, key: AgentKey, command: &str) -> Result<()> {
        eprintln!("task {} agent {}: typed {command}", key.task, key.agent);
        self.paste_into_terminal(key, command, Some(&command.into()))
    }

    /// Types the command opening one of the agent's own menus as keys, into an emptied line, as Orca does: a paste with
    /// its Enter right behind can stay in the input box (opencode still completes the command then). All of it at once,
    /// not a key at a time: the poller comes by four times a second, and a key of the user's meanwhile stops it.
    pub(crate) fn type_menu(&mut self, key: AgentKey, command: &str) -> Result<()> {
        let process = self.session_id(key).ok_or(UserError::AgentNotRunning)?;
        eprintln!("task {} agent {}: typing {command}", key.task, key.agent);
        self.live.in_menu.insert(key, InMenu { process, used: Instant::now(), left: None, clicked: None });
        let process = Some(process);
        let steps = [format!("\u{15}{command}"), "\r".into()].map(duolo_agent::ask::Step::Keys).into();
        self.live.typing.insert(key, Typing { steps, gap: MENU_ENTER_AFTER, next: Instant::now(), process });
        self.note_turn(key);
        self.changes.raise();
        Ok(())
    }

    /// The agent waits for the user, where an Enter would answer for them: it says so (or an approval is on the
    /// screen), or, for one that does not report its status, a choice with the cursor it declares is on the
    /// screen (an approval in words Duolo does not know, e.g. in another language). Only that cursor: the common
    /// ones also mark the user's own past messages in some agents, which a numbered request would look like.
    /// Also a dialog in its own `choosing` words (Gemini asking how to sign in again), which it does not report.
    pub(crate) fn waits_for_user(&mut self, key: AgentKey) -> bool {
        if self.live.typing.contains_key(&key) || self.form_on_screen(key) {
            return true;
        }
        let screen = self.plugin_of(key).map(|p| p.screen().clone()).unwrap_or_default();
        let Some(session) = self.sessions.get_mut(&key) else { return false };
        session_waits_for_user(session, &screen)
    }

    /// 替用户发一句话（粘贴并回车）。Agent 停在要选的列表上（信任目录、是否升级、是否允许）时，
    /// 回车会变成替用户选，所以先排着，等用户选完再发。
    pub fn submit(&mut self, key: AgentKey, message: impl Into<Outgoing>) -> Result<()> {
        let mut message = message.into();
        self.require_task_plugin(key.task)?;
        self.note_turn(key);
        // A chat has no dialog an Enter could answer. While it works, the chat puts the message into the running turn
        // or keeps it until that ends (see `Chat::send`); by its number the user can still take it back.
        if self.chats.contains_key(&key) {
            message.delivery.get_or_insert_with(|| self.new_delivery());
        }
        if let Some(chat) = self.chats.get_mut(&key) {
            let status = chat.status();
            if chat.is_closed() || matches!(status, duolo_chat::Status::Exited { .. }) {
                return Err(UserError::AgentNotRunning.into());
            }
            // Spoken to: it no longer goes on by itself after a usage limit. Not when the message can't get there.
            self.user_took_over(key);
            if message.in_person {
                self.release_held(key);
            }
            match status {
                // Kept here until the chat has picked its session up, and after what was kept before (see
                // `Engine::chat_ready`).
                duolo_chat::Status::Starting => {
                    self.live.pending.entry(key).or_default().push(message);
                    self.changes.raise();
                }
                _ if !self.chat_ready(key) => {
                    self.live.pending.entry(key).or_default().push(message);
                    self.changes.raise();
                }
                _ => {
                    let delivery = message.delivery;
                    if let Some(chat) = self.chats.get(&key) {
                        chat.send(message);
                        self.mark_findings_in_flight(key, delivery, FindingsDelivery::InChat);
                        self.changes.raise();
                    }
                }
            }
            return Ok(());
        }
        if self.session_mut(key).ok_or(UserError::AgentNotRunning)?.poll_exit().is_some() {
            return Err(UserError::AgentNotRunning.into());
        }
        if message.in_person {
            self.release_held(key);
        }
        // Behind messages already waiting: they go first.
        let waiting = self.has_pending(key);
        if !waiting && self.accepts_message(key) {
            self.type_message(key, &message)?;
        } else {
            let reason = if waiting { "behind earlier messages" } else { self.hold_reason(key) };
            eprintln!(
                "message {} for task {} agent {} queued: {reason}",
                message.delivery.map_or_else(|| "-".into(), |d| d.to_string()),
                key.task,
                key.agent
            );
            self.queue_message(key, message);
        }
        // Once it got there (or waits its turn): typing it failing leaves the wait as it was.
        self.user_took_over(key);
        Ok(())
    }

    /// Words the user said at this computer, to send as if typed: they go into the input box as the user's own
    /// paste (joining what is there, like typing), and the caller then presses Enter for them with
    /// [`Engine::press_enter_for_user`] once [`Engine::dictation_written`] says the paste is in, after the returned
    /// delay (the agent's paste delay). Not a message Duolo sends for them: no queue, the agent keeps what arrives
    /// while it works as it does typed input. Sent as a message instead (None returned) where typing can't do that:
    /// a chat has no input box, and an agent at work that isn't declared to keep what is typed meanwhile
    /// ([`duolo_agent::Keys::takes_messages_while_working`]) would drop it, so it waits in the queue for the turn
    /// to end. `transform` is what the prompt hooks made of `text` ([`crate::ops::send_dictated`]).
    pub fn dictate(
        &mut self,
        key: AgentKey,
        text: &str,
        transform: Option<duolo_core::PromptTransform>,
    ) -> Result<Option<Duration>> {
        let mut wait = None;
        self.send_transformed(key, text, transform, |engine, sent| {
            wait = engine.type_for_user(key, sent)?;
            Ok(())
        })?;
        Ok(wait)
    }

    /// [`Engine::dictate`] after the prompt hooks.
    fn type_for_user(&mut self, key: AgentKey, text: &str) -> Result<Option<Duration>> {
        if self.chats.contains_key(&key) || self.drops_input_now(key) {
            self.submit(key, Outgoing { in_person: true, ..text.into() })?;
            return Ok(None);
        }
        // As `submit` does: an agent that has exited gets nothing typed, and the caller no wait for the paste.
        if self.session_mut(key).ok_or(UserError::AgentNotRunning)?.poll_exit().is_some() {
            return Err(UserError::AgentNotRunning.into());
        }
        self.paste(key, text, false)?;
        let declared = self.plugin_of(key).map(|p| p.keys().submit_delay_ms).unwrap_or_default();
        Ok(Some(Duration::from_millis(crate::engine::submit_delay_ms(declared))))
    }

    /// Everything [`Engine::dictate`] pasted has reached the agent's terminal (a long paste waits there while the
    /// agent reads slowly): the Enter's delay counts from now, or the agent takes the Enter as a new line in it.
    pub fn dictation_written(&self, key: AgentKey) -> bool {
        self.sessions.get(&key).is_none_or(Session::written)
    }

    /// Enter pressed as the user would, after [`Engine::dictate`]. Not when the agent waits for an answer on
    /// screen (a dialog, a form, an approval): the Enter would pick an option for them, so the words stay in the
    /// input box and this returns false.
    pub fn press_enter_for_user(&mut self, key: AgentKey) -> Result<bool> {
        if self.waits_for_user(key) || self.sessions.get(&key).is_some_and(Session::shows_dialog) {
            eprintln!(
                "task {} agent {}: dictated words left in the input box, a dialog is on screen",
                key.task, key.agent
            );
            return Ok(false);
        }
        self.write(key, b"\r")?;
        Ok(true)
    }

    /// As when no Enter pressed so far is waited for any more ([`AWAITING_WORKING_WINDOW`]).
    #[cfg(all(test, unix))]
    pub(crate) fn stop_awaiting_reports(&mut self, key: AgentKey) {
        let long_ago = Instant::now().checked_sub(AWAITING_WORKING_WINDOW).unwrap();
        let waiting = self.live.enters.get_mut(&key).into_iter().flat_map(|turns| turns.waiting.iter_mut());
        waiting.for_each(|(_, at)| *at = long_ago);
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
        // Taken off while pasting, so the paste is not read as the user's typing; back as it was if it fails.
        let held = self.live.held.remove(&key);
        if let Err(err) = self.paste_into_terminal(key, &text, Some(message)) {
            if let Some(held) = held {
                self.live.held.insert(key, held);
            }
            return Err(err);
        }
        let delivery = self.take_over_input_box(key, message, held);
        eprintln!(
            "message {} for task {} agent {} typed ({} chars, agent {})",
            message.delivery.map_or_else(|| "-".into(), |d| d.to_string()),
            key.task,
            key.agent,
            text.chars().count(),
            self.agent_status(key).code()
        );
        if self.live.submitting.get(&key).is_some_and(|s| s.delay.is_some()) {
            self.mark_findings_in_flight(key, delivery, FindingsDelivery::AwaitingEnter);
        } else {
            self.confirm_findings(key, delivery);
        }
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

    /// `message` was typed after what the input box held (`held`), as in Orca: the user's draft, or Duolo's own
    /// message the user typed over (its Enter never pressed). Its Enter sends them along, so the box is no longer
    /// held, and what rode on Duolo's message there rides on this one: it is saved as sent once that Enter is
    /// pressed. Returns the number the findings on this message go by.
    fn take_over_input_box(&mut self, key: AgentKey, message: &Outgoing, held: Option<Held>) -> Option<u64> {
        let Some(held) = held else { return message.delivery };
        eprintln!("task {} agent {}: a message went after what the input box holds", key.task, key.agent);
        let Some(from) = held.unsent.and_then(|m| m.delivery) else { return message.delivery };
        if held.process.is_none() || held.process != self.session_id(key) {
            // Typed into a process that is gone: it did not go.
            self.drop_findings(key, Some(from));
            return message.delivery;
        }
        match message.delivery {
            Some(to) => {
                self.renumber_findings(key, from, to);
                Some(to)
            }
            None => {
                // This message has no number of its own: it goes by the held one's, so its Enter confirms them.
                if let Some(submit) = self.live.submitting.get_mut(&key) {
                    submit.message.delivery.get_or_insert(from);
                }
                Some(from)
            }
        }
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
        self.send_message_with(task, text, sent, &[], vec![], false)
    }

    /// Sends review findings to `task`'s writer and marks them sent only once delivered (immediately when the agent
    /// takes the message, or later when the queued or in-flight message carrying them goes): the message gets its own
    /// number ([`Outgoing::delivery`]) and they ride on it.
    pub(crate) fn send_findings_message(
        &mut self,
        task: TaskId,
        round: u32,
        items: &[u32],
        text: &str,
        sent: &str,
    ) -> Result<()> {
        let key = self.writer_key(task)?;
        let delivery = (!items.is_empty()).then(|| self.new_delivery());
        if let Some(delivery) = delivery {
            self.live.pending_findings.entry(key).or_default().push(PendingFindings {
                round,
                items: items.to_vec(),
                delivery,
                state: FindingsDelivery::Queued,
            });
        }
        let message = Outgoing { text: sent.into(), delivery, ..Outgoing::default() };
        if let Err(err) = self.send_numbered(task, text, &[], message) {
            self.take_findings(key, delivery);
            return Err(err);
        }
        // Not queued anywhere nor in flight: it went with the start (the request it became).
        let waiting = self.live.pending_findings.get(&key).into_iter().flatten().any(|pf| {
            Some(pf.delivery) == delivery
                && (pf.state != FindingsDelivery::Queued
                    || self.live.pending.get(&key).is_some_and(|q| q.iter().any(|m| m.delivery == delivery)))
        });
        if !waiting {
            self.confirm_findings(key, delivery);
        }
        Ok(())
    }

    /// [`Engine::send_message_as`] with images (files under `attachments/`); the text may then be empty. `in_person`:
    /// see [`Outgoing::in_person`].
    pub(crate) fn send_message_with(
        &mut self,
        task: TaskId,
        text: &str,
        sent: &str,
        images: &[Image],
        references: Vec<duolo_chat::ContextReference>,
        in_person: bool,
    ) -> Result<()> {
        let message = Outgoing { text: sent.into(), references, in_person, ..Outgoing::default() };
        self.send_numbered(task, text, images, message)
    }

    /// [`Engine::send_message_with`] where `message` may carry a number ([`Outgoing::delivery`]); it is given the
    /// images here.
    fn send_numbered(&mut self, task: TaskId, text: &str, images: &[Image], message: Outgoing) -> Result<()> {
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
        let initial = (becomes_prompt && message.text != text).then_some((key.agent, message.text.as_str()));
        if becomes_prompt && !images.is_empty() {
            self.update(|state| {
                state.task_mut(task).ok_or(UserError::TaskNotFound)?.images = images.to_vec();
                Ok(())
            })?;
        }
        self.name_task_with_prompt(task, text, None, initial)?;
        let delivery = message.delivery;
        let message = Outgoing { text: message.text.trim().to_string(), images: files, ..message };
        if self.is_running(key) {
            self.submit(key, message)
        } else {
            // Given with the start: what rides on it follows the start's prompt (a chat that fails its handshake, or
            // a terminal that exits before the paste, has not sent it). On the prompt of an earlier start, if any.
            let given = delivery.filter(|_| becomes_prompt || is_request);
            let numbered = given.filter(|_| !self.live.start_prompt.contains_key(&key));
            let moved = given.map(|id| {
                let start = *self.live.start_prompt.entry(key).or_insert(id);
                (id, start, self.renumber_findings(key, id, start))
            });
            if let Err(err) = self.start_agent(key) {
                // Not started: the message was not taken, nor numbered as the start's prompt; what rides on it is
                // under its own number again, for the caller to take back (not what rode on that prompt before).
                if numbered.is_some() && self.live.start_prompt.get(&key).copied() == numbered {
                    self.live.start_prompt.remove(&key);
                }
                if let Some((id, start, at)) = moved {
                    for pf in
                        self.live.pending_findings.get_mut(&key).into_iter().flatten().filter(|pf| pf.delivery == start)
                    {
                        if at.iter().any(|(round, items)| *round == pf.round && *items == pf.items) {
                            pf.delivery = id;
                        }
                    }
                }
                return Err(err);
            }
            if !becomes_prompt && !is_request {
                self.queue_message(key, message);
            }
            Ok(())
        }
    }

    /// The findings riding on message `from` to `key` ride on message `to` instead; returns which (round, items).
    fn renumber_findings(&mut self, key: AgentKey, from: u64, to: u64) -> Vec<(u32, Vec<u32>)> {
        let mut moved = Vec::new();
        for pf in self.live.pending_findings.get_mut(&key).into_iter().flatten() {
            if pf.delivery == from && from != to {
                pf.delivery = to;
                moved.push((pf.round, pf.items.clone()));
            }
        }
        moved
    }

    /// Takes message `delivery` off `key`'s queue: it is queued again (or sent by the chat) as a new process's own.
    pub(crate) fn drop_delivery(&mut self, key: AgentKey, delivery: u64) {
        if let Some(queue) = self.live.pending.get_mut(&key) {
            queue.retain(|queued| queued.delivery != Some(delivery));
            if queue.is_empty() {
                self.live.pending.remove(&key);
            }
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
        self.live.typed.remove(&key);
        self.live.settled.remove(&key);
    }

    /// 刚启动的 Agent 准备好之后再发这句话（并回车）。
    pub(crate) fn queue_message(&mut self, key: AgentKey, message: impl Into<Outgoing>) {
        let mut message = message.into();
        self.note_turn(key);
        if message.in_person {
            self.release_held(key);
        }
        if self.surface_of(key) == duolo_core::Surface::Chat {
            message.delivery.get_or_insert_with(|| self.new_delivery());
        }
        // The chat keeps its own queue. Until it is ready, here: a chat that fails to start would lose them.
        let ready = self.chats.get_mut(&key).is_some_and(|c| {
            !c.is_closed() && !matches!(c.status(), duolo_chat::Status::Starting | duolo_chat::Status::Exited { .. })
        });
        if ready && self.chat_ready(key) {
            let delivery = message.delivery;
            if let Some(chat) = self.chats.get(&key) {
                chat.send(message);
                self.mark_findings_in_flight(key, delivery, FindingsDelivery::InChat);
                self.changes.raise();
            }
            return;
        }
        self.live.pending.entry(key).or_default().push(message);
        self.changes.raise();
    }

    /// Like [`Engine::queue_message`], but never given to the process running now, which is about to be replaced.
    pub(crate) fn queue_for_restart(&mut self, key: AgentKey, message: impl Into<Outgoing>) {
        let mut message = message.into();
        self.note_turn(key);
        if self.surface_of(key) == duolo_core::Surface::Chat {
            message.delivery.get_or_insert_with(|| self.new_delivery());
        }
        self.live.pending.entry(key).or_default().push(message);
        self.changes.raise();
    }

    /// Like [`Engine::queue_message`], but ahead of messages already waiting (a new session's prompt or resume note).
    /// Duolo's own: not shown to the user as waiting, nor cancelled with theirs.
    pub(crate) fn queue_first(&mut self, key: AgentKey, message: impl Into<Outgoing>) {
        self.note_turn(key);
        let mut message = message.into();
        let delivery = match message.delivery {
            Some(d) => d,
            None => self.new_delivery(),
        };
        message.delivery = Some(delivery);
        self.live.own_queued.insert(delivery);
        // Given again by a new process's start: its copy taken off the one before does not go twice.
        self.drop_delivery(key, delivery);
        self.live.pending.entry(key).or_default().insert(0, message);
        let ready = self
            .chats
            .get_mut(&key)
            .is_some_and(|c| !matches!(c.status(), duolo_chat::Status::Starting | duolo_chat::Status::Exited { .. }));
        if ready {
            self.chat_ready(key);
        }
    }

    /// Answers the form its agent asks in chat mode ([`EventKind::Prompt`] `prompt`, with questions), one answer
    /// for each question. `promptChanged` when it no longer asks that, or the answers don't fit its questions.
    pub fn answer_form(&mut self, task: TaskId, answers: &[duolo_core::FormAnswer], prompt: u64) -> Result<()> {
        let key = self.writer_key(task)?;
        if !self.chats.contains_key(&key) {
            return self.answer_hook_form(key, answers, prompt);
        }
        let chat = self.chats.get(&key).ok_or(UserError::PromptChanged)?;
        let open = self.live.prompt.get(&key).filter(|p| p.seq == Some(prompt));
        let asked = chat.ask().filter(|ask| open.is_some_and(|p| p.id == format!("ask:{}", ask.id)));
        match asked {
            Some(ask) if chat.answer_form(ask.id, answers) => {
                self.note_turn(key);
                Ok(())
            }
            _ => Err(UserError::PromptChanged.into()),
        }
    }

    /// A form asked in the terminal (told by its hook): its answers are pressed a step at a time from now (see
    /// [`Typing`]). `promptChanged` when it no longer asks it, it is being answered, or the answers don't fit.
    fn answer_hook_form(&mut self, key: AgentKey, answers: &[duolo_core::FormAnswer], prompt: u64) -> Result<()> {
        let open = self.live.prompt.get(&key).filter(|p| p.seq == Some(prompt));
        let form = self.live.forms.get(&key).filter(|f| open.is_some_and(|p| p.id == format!("form:{}", f.id)));
        let (Some(form), false) = (form, self.live.typing.contains_key(&key)) else {
            return Err(UserError::PromptChanged.into());
        };
        let plugin = self.plugin_of(key)?;
        let spec = plugin.ask().ok_or(UserError::PromptChanged)?;
        let steps = duolo_agent::ask::steps(spec, &form.questions, answers).ok_or(UserError::PromptChanged)?;
        if !self.form_on_screen(key) {
            return Err(UserError::PromptChanged.into());
        }
        let gap = Duration::from_millis(spec.step_ms);
        let process = self.session_id(key);
        self.hold_mine(key);
        self.live.typing.insert(key, Typing { steps: steps.into(), gap, next: Instant::now(), process });
        self.note_turn(key);
        Ok(())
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
        if self.live.typing.contains_key(&key) || self.form_on_screen(key) {
            return Err(UserError::PromptChanged.into());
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
        self.key_in_menu(key, bytes);
        if let Some(switch) = self.live.switched.get_mut(&key) {
            switch.asks = false;
        }
        self.leave_form_to_user(key);
        self.hold_mine(key);
        self.typed_to(key);
        self.sessions.get_mut(&key).ok_or(UserError::AgentNotRunning)?.write(bytes)
    }

    /// 在等用户、可是认不出要选什么时，终端底部的画面（手机照着它按键，见 [`Engine::press_keys`]）。
    /// 认出了提示、聊天模式、没在等用户时为 None。
    pub fn waiting_screen(&mut self, task: TaskId) -> Option<String> {
        let key = self.writer_key(task).ok()?;
        if self.chats.contains_key(&key) || self.prompt_still_open(key) {
            return None;
        }
        if self.agent_status(key) != AgentStatus::NeedsInput {
            return None;
        }
        self.sessions.get(&key).map(|s| s.tail(SCREEN_LINES)).filter(|text| !text.trim().is_empty())
    }

    /// The prompt last recorded for `task` is what its agent still asks, so it can be answered by its options.
    /// False once the screen shows something else, such as the next question of a form or one that a number
    /// cannot answer (see [`parse_prompt`]): the phone then answers from the screen ([`Engine::waiting_screen`]).
    pub fn prompt_open(&self, task: TaskId) -> bool {
        self.writer_key(task).is_ok_and(|key| self.prompt_still_open(key))
    }

    fn prompt_still_open(&self, key: AgentKey) -> bool {
        let Some(open) = self.live.prompt.get(&key) else { return false };
        if let Some(form) = self.live.forms.get(&key) {
            return open.id == format!("form:{}", form.id);
        }
        self.chats.contains_key(&key) || self.prompt_on_screen(key).is_some_and(|(id, _)| id == open.id)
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

    /// Stops what the agent is doing. In chat mode, what the user wrote meanwhile is held until they send it.
    pub fn interrupt(&mut self, task: TaskId) -> Result<()> {
        self.interrupt_keeping(task, true)
    }

    /// The same from a phone of an older version. It doesn't show what is held ([`Engine::waiting_messages`]), so nothing it can't take
    /// back is left behind: messages the agent has not read are dropped. Those held already stay.
    pub(crate) fn interrupt_from_phone(&mut self, task: TaskId) -> Result<()> {
        self.interrupt_keeping(task, false)
    }

    fn interrupt_keeping(&mut self, task: TaskId, keep: bool) -> Result<()> {
        let key = self.writer_key(task)?;
        if let Some(chat) = self.chats.get(&key) {
            // Review findings go back to the review, where they can be sent again; Duolo's own messages are dropped.
            let words = |m: &Outgoing| {
                let findings = self.live.pending_findings.get(&key).into_iter().flatten();
                let words = self.is_users(key, m) && !findings.into_iter().any(|pf| Some(pf.delivery) == m.delivery);
                words && (keep || m.held)
            };
            let mut dropped = chat.cancel(words);
            // The same for those kept while it was starting.
            let kept = self.live.pending.get(&key).cloned().unwrap_or_default();
            let (mut kept, others): (Vec<Outgoing>, Vec<Outgoing>) = kept.into_iter().partition(words);
            kept.iter_mut().for_each(|m| m.held = true);
            if kept.is_empty() {
                self.live.pending.remove(&key);
            } else {
                self.live.pending.insert(key, kept);
            }
            dropped.extend(others);
            self.will_not_go(key, &dropped);
            self.changes.raise();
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
        self.live.forms.remove(&key);
        self.live.typing.remove(&key);
        self.unsettle(key);
        if let (Some(rewrites), Some(successor)) = (self.live.rewrites.remove(&key), successor) {
            self.live.rewrites.entry(successor).or_default().extend(rewrites);
        }
        self.forget_sent_images(key);
        self.live.enters.remove(&key);
        // Its start's prompt is its own (the successor's start gives it another): findings riding on it that did not
        // go can be handed back again, and so can those riding on Duolo's other messages to it (its notes).
        self.live.start_prompt.remove(&key);
        let (own, queued): (Vec<Outgoing>, Vec<Outgoing>) =
            self.take_unsent(key).into_iter().partition(|m| self.is_own(m));
        self.say_cut_short(key);
        self.drop_findings_of(key, &own);
        // Findings left are those riding on `queued` (see `Engine::take_unsent`): they go with them.
        let findings = self.live.pending_findings.remove(&key).unwrap_or_default();
        if let Some(successor) = successor.filter(|_| !queued.is_empty()) {
            self.live.pending.entry(successor).or_default().extend(queued);
            if !findings.is_empty() {
                self.live.pending_findings.entry(successor).or_default().extend(findings);
            }
        }
    }

    /// 任务关闭后不再跟着它的 Agent。
    pub(crate) fn forget_task(&mut self, task: TaskId) {
        self.live.watchers.retain(|k, _| k.task != task);
        self.live.status.retain(|k, _| k.task != task);
        self.live.status_since.retain(|k, _| k.task != task);
        self.live.settling.retain(|k, _| k.task != task);
        self.live.prompt.retain(|k, _| k.task != task);
        self.live.forms.retain(|k, _| k.task != task);
        self.live.typing.retain(|k, _| k.task != task);
        self.live.typed.retain(|k, _| k.task != task);
        self.live.in_menu.retain(|k, _| k.task != task);
        self.live.pending.retain(|k, _| k.task != task);
        self.live.last_sent.retain(|k, _| k.task != task);
        self.live.pending_findings.retain(|k, _| k.task != task);
        self.live.unsaved_findings.retain(|(t, _, _)| *t != task);
        self.live.enters.retain(|k, _| k.task != task);
        self.live.start_prompt.retain(|k, _| k.task != task);
        self.live.sent_images.retain(|k, _| k.task != task);
        self.live.submitting.retain(|k, _| k.task != task);
        self.live.held.retain(|k, _| k.task != task);
        self.live.rewrites.retain(|k, _| k.task != task);
        self.live.settled.retain(|k| k.task != task);
        self.live.diff.remove(&task);
        self.launch_env.retain(|k, _| k.task != task);
        self.forget_quota_waits(task);
        self.releases.retain(|(t, _), _| *t != task);
        self.reviewed_from.retain(|k, _| k.task != task);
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
pub(crate) mod tests {
    use std::thread;

    use std::sync::Mutex;

    use duolo_core::{Command, CommandResult, Paths, ProjectId};

    use super::*;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// A repository, and `script` (sh) as the writing agent.
    pub(crate) fn engine(script: &str) -> (tempfile::TempDir, Engine, ProjectId) {
        engine_with(script, "")
    }

    /// `extra` 追加在 `[agents.claude]` 后面，例如关掉由 Duolo 定会话编号。
    fn engine_with(script: &str, extra: &str) -> (tempfile::TempDir, Engine, ProjectId) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "--template=", "-b", "main"]);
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
    fn a_deferred_quota_event_gets_its_real_sequence_on_the_next_poll() {
        let (_dir, mut engine, project) = engine("sleep 30");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        let lock = duolo_core::Store::new(engine.paths.events().join(format!("{}.jsonl", task.0))).lock().unwrap();
        let kind = engine.state.task(task).unwrap().agent(key.agent).unwrap().kind.clone();
        engine.wait_for_quota(key, &kind, "", crate::Cause::RanOut, Default::default());
        assert!(engine.busy());
        assert!(engine.poll_events().iter().all(|e| !matches!(e.kind, EventKind::NoAccountLeft { .. })));
        drop(lock);
        let events = engine.poll_events();
        let seq = events.iter().find(|e| matches!(e.kind, EventKind::NoAccountLeft { .. })).unwrap().seq;
        assert!(seq > 0);
        assert_eq!(engine.quota_wait(task).unwrap().seq, seq);
        assert!(!engine.live.log.has_deferred());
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
        let (spec, _) = engine.session_spec(key, true, None, None).unwrap();
        let path = paths.image(&image).unwrap().display().to_string();
        assert!(spec.args.iter().any(|a| a.contains(&path)), "{:?}", spec.args);
        // Its image gone before a new session: not started with the words alone.
        std::fs::remove_file(&path).unwrap();
        let refused = engine.session_spec(key, true, None, None).unwrap_err();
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

    /// [`crate::ops::follow_chosen_account`], for a test that holds the engine itself.
    #[cfg(unix)]
    fn follow(engine: &mut Engine, task: duolo_core::TaskId, account: &str) -> anyhow::Result<()> {
        let accounts = engine.accounts_of(&engine.writer_kind(task).unwrap())?;
        engine.follow_chosen_account(engine.writer_key(task)?, account, &accounts, false)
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
                repos: Vec::new(),
                model: None,
                bases: Default::default(),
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
        assert_eq!(
            result,
            CommandResult { ok: false, task: None, error: Some("taskNotFound".into()), ..Default::default() }
        );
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
        // The screen once it has settled: read as soon as "Blue" shows, the rest of its line may still be on the way,
        // and a key pressed against that screen would be refused as answering another.
        let mut last = None;
        let screen = loop {
            engine.poll_events();
            let now = engine.waiting_screen(task).filter(|s| s.contains("Blue"));
            if let Some(settled) = now.as_ref().filter(|_| now == last) {
                break settled.clone();
            }
            last = now;
            assert!(Instant::now() < deadline, "no screen to answer from");
            thread::sleep(Duration::from_millis(100));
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
    /// An agent that reads hooks only from its own file (Codex): Duolo's are merged into the file in the agent's
    /// home and recorded as approved there, the user's own hooks kept as they were.
    #[cfg(unix)]
    #[test]
    fn hooks_go_into_the_agents_own_file() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        // The probe cache uses canonical paths. Launch through env to keep the mock version separate from sh.
        let config =
            "writer = \"codex\"\n[agents.codex]\ncommand = \"env\"\nargs = [\"sh\", \"-c\", \"cat\", \"agent\"]\n";
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let home = dir.path().join("user-home");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        let user = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"mine.sh"}]}]}}"#;
        std::fs::write(home.join(".codex/hooks.json"), user).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(home.clone());
        duolo_core::process::remember("env", &["--version".to_string()], "codex-cli 0.177.3");
        engine.set_hook_program(dir.path().join("duolo"));
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let hooks: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(home.join(".codex/hooks.json")).unwrap()).unwrap();
        assert_eq!(hooks["hooks"]["Stop"][0]["hooks"][0]["command"], "mine.sh", "the user's hooks are kept");
        let pre = &hooks["hooks"]["PreToolUse"][0];
        assert_eq!(pre["matcher"], "^request_user_input$");
        assert!(pre["hooks"][0]["command"].as_str().unwrap().starts_with(": duolo-hook;"));
        let approved = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap();
        assert!(approved.contains("hooks.json:pre_tool_use:0:0") && approved.contains("trusted_hash"), "{approved}");
        engine.shutdown();
    }

    /// A form told by the agent's `PreToolUse` hook (Claude Code's AskUserQuestion, see `duolo_agent::ask`): offered
    /// once its screen takes keys, answered all at once, the answers pressed a step at a time as the agent's own
    /// selector takes them; its `PostToolUse` ends it.
    #[cfg(unix)]
    #[test]
    fn a_form_told_by_a_hook_is_answered_by_keys() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let hook = dir.path().join("hook.sh");
        std::fs::write(
            &hook,
            "f=\"$DUOLO_HOOK_DIR/$(date +%s)$$-$1.json\"; cat > \"$f.tmp\" && mv \"$f.tmp\" \"$f\"\n",
        )
        .unwrap();
        let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_use_id":"t1","tool_input":{"questions":[{"question":"Pick a size","header":"Size","options":[{"label":"Small"},{"label":"Large"}]},{"question":"Pick colors","multiSelect":true,"options":[{"label":"Red"},{"label":"Blue"}]}]}}"#;
        let done = r#"{"hook_event_name":"PostToolUse","tool_name":"AskUserQuestion","tool_use_id":"t1"}"#;
        let script = format!(
            "stty raw -echo; printf '%s' '{ask}' | sh {hook} 1; sleep 0.3; \
             printf 'Pick a size\\r\\n  1. Small\\r\\n  2. Large\\r\\nenter to select'; \
             bytes=$(head -c 7 | od -An -tu1 | tr -s ' '); printf '\\033[2J\\033[Hgot:%s\\r\\n' \"$bytes\"; \
             printf '%s' '{done}' | sh {hook} 2; cat",
            hook = hook.display()
        );
        let config = format!(
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\nsession_id_args = []\n"
        );
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        duolo_core::process::remember("sh", &["--version".to_string()], "2.1.300 (Claude Code)");
        engine.set_hook_program(hook.clone());
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !engine.prompt_open(task) {
            engine.poll_events();
            assert!(Instant::now() < deadline, "no form");
            thread::sleep(Duration::from_millis(20));
        }
        let digest = engine.digest(task).prompt.unwrap();
        assert!(digest.options.is_empty() && digest.questions.len() == 2 && digest.questions[1].multi);
        assert_eq!((digest.question.as_str(), digest.questions[0].other), ("Pick a size", true));
        assert_eq!(engine.waiting_screen(task), None, "answered by the form, not the screen");
        assert!(engine.answer(task, 0, Some(digest.seq)).is_err(), "a form is not answered by one option");
        let pick = |picked: Vec<usize>| duolo_core::FormAnswer { picked, text: String::new() };
        assert!(engine.answer_form(task, &[pick(vec![1])], digest.seq).is_err(), "an answer for each question");
        assert!(engine.answer_form(task, &[pick(vec![1]), pick(vec![0, 1])], digest.seq + 1).is_err(), "stale");
        engine.answer_form(task, &[pick(vec![1]), pick(vec![0, 1])], digest.seq).unwrap();
        assert!(engine.answer_form(task, &[pick(vec![0]), pick(vec![0])], digest.seq).is_err(), "being answered");
        // 2 (Large), 1 and 2 (Red, Blue), → (on to Submit), Enter.
        wait_screen(&mut engine, key, "got: 50 49 50 27 91 67 13");
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.prompt_open(task) || !engine.live.forms.is_empty() {
            engine.poll_events();
            assert!(Instant::now() < deadline, "the form is still open");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(engine.live.typing.is_empty());
        engine.shutdown();
    }

    #[cfg(unix)]
    #[test]
    fn taking_over_a_form_stops_the_remaining_keys() {
        let (_dir, mut engine, project) = engine("stty raw -echo; printf 'Pick a size\\r\\nenter to select'; cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "enter to select");
        let tool = "AskUserQuestion";
        let input = serde_json::json!({"questions":[{"question":"Pick a size","options":[{"label":"Small"}]}]});
        let questions = engine.plugin_of(key).unwrap().form(tool, &input).unwrap();
        engine.live.forms.insert(key, HookForm { id: "t1".into(), tool: tool.into(), questions, manual: false });
        engine.poll_events();
        let prompt = engine.digest(task).prompt.unwrap().seq;
        let answers = [duolo_core::FormAnswer { picked: vec![], text: "Large".into() }];
        engine.answer_form(task, &answers, prompt).unwrap();
        engine.poll_typing();
        engine.submit(key, "later").unwrap();
        assert_eq!(engine.queued_texts(key).unwrap(), ["later"]);
        engine.user_typed(key, b"\x1b[12;4R");
        assert!(engine.live.typing.contains_key(&key), "terminal replies are not user input");
        engine.write(key, b"\x1b").unwrap();
        engine.poll_events();
        assert!(!engine.live.typing.contains_key(&key));
        assert!(engine.answer_form(task, &answers, prompt).is_err());
        assert!(engine.waiting_screen(task).unwrap().contains("Pick a size"));
        engine.shutdown();
    }

    /// A question answered with a number, then a checkbox form on the same wait: the first stops being offered by
    /// its options (the phone would answer a question no longer asked), the form is answered from the screen.
    #[cfg(unix)]
    #[test]
    fn a_checkbox_form_after_a_question_is_answered_from_the_screen() {
        // Report the state directly so the first byte read is the user's choice, never part of an OSC reply.
        let script = "stty raw -echo; \
                      printf '\\033]7501;state=blocked:kind=question\\033\\\\Pick a size\\r\\n❯ 1. Small\\r\\n  2. Large\\r\\n'; \
                      test \"$(head -c 1)\" = 1 || exit 1; \
                      printf '\\033[2J\\033[HFeatures\\r\\n❯ 1. [ ] Auth\\r\\n  2. [ ] Billing\\r\\n'; \
                      exec perl -e '$|=1; while (sysread(STDIN,$c,1)) { printf(\"got:%d \", ord($c)) }'";
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !engine.prompt_open(task) {
            engine.poll_events();
            assert!(Instant::now() < deadline, "no prompt");
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(engine.waiting_screen(task), None, "answered by its options");
        let seq = engine.live.prompt[&key].seq;
        engine.answer(task, 0, seq).unwrap();
        let screen = loop {
            engine.poll_events();
            if let Some(screen) = engine.waiting_screen(task).filter(|s| s.contains("Billing")) {
                break screen;
            }
            assert!(Instant::now() < deadline, "no screen for the form");
            thread::sleep(Duration::from_millis(20));
        };
        assert!(!engine.prompt_open(task), "the size question is no longer asked");
        assert!(screen.contains("[ ] Auth"), "{screen}");
        engine.press_keys(task, &["space".into(), "tab".into()], &screen).unwrap();
        wait_screen(&mut engine, key, "got:32 got:9");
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
        wait_screen(&mut engine, key, "got:next");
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
        // Discarding a queued message also drops its recorded prompt rewrite.
        let queued_transform =
            Some(duolo_core::PromptTransform { sent: "queued text".into(), plugins: vec!["polite".into()] });
        engine
            .send_transformed(key, "orig queued", queued_transform, |engine, sent| {
                engine.queue_message(key, sent);
                Ok(())
            })
            .unwrap();
        assert_eq!(engine.live.rewrites.get(&key).map(|q| q.len()), Some(3));
        engine.clear_queued(key).unwrap();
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

    /// A restart (another model, permission) whose resume first refuses an optional option: resumed again without
    /// it, and when that fails too it stops there, its request not given again to a new session.
    #[test]
    fn a_restart_resumed_again_without_an_option_still_does_not_start_over() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        // Once armed: a resume with the option refuses it, one without it fails (no session to resume).
        let armed = dir.path().join("armed");
        let script = format!(
            "[ -e '{}' ] && case \"$*\" in *--sys*again*|*again*--sys*) echo \"error: unknown option '--sys'\"; \
             exit 1;; *again*) exit 3;; esac; exec cat",
            armed.display()
        );
        let manifest = format!(
            "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"sh\"\n\
             [start]\nargs = [\"-c\", {}, \"toy\"]\nresume_args = [\"again\"]\n\
             instructions_args = [\"--sys\", \"{{instructions}}\"]\nprompt = \"argument\"\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\n",
            serde_json::to_string(&script).unwrap()
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        // Instructions are only given when the `duolo` command is there to talk about.
        engine.set_cli_dir(dir.path().join("bin"));
        let toy = duolo_core::AgentKind("toy".into());
        let opts = crate::TaskOptions { writer: Some(toy.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        std::fs::write(&armed, "").unwrap();
        engine.relaunch(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while engine.retry_failed_resumes().is_empty() {
            assert!(Instant::now() < deadline, "not resumed again without the option");
            thread::sleep(Duration::from_millis(100));
        }
        assert!(engine.refuses(Some(&toy), "--sys"));
        let again = engine.session_id(key).unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            assert!(engine.retry_failed_resumes().is_empty(), "started over with the request");
            thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(engine.session_id(key), Some(again));
        assert!(engine.keep_session.is_empty());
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

    /// The agent `old` at a script of its own: `says` prints its version, `rest` is what it does otherwise.
    #[cfg(unix)]
    fn versioned_agent(home: &std::path::Path, says: &str, rest: &str, manifest: &str) -> std::path::PathBuf {
        let plugin = home.join("agents/old");
        std::fs::create_dir_all(&plugin).unwrap();
        let program = plugin.join("old-agent");
        let script = format!("#!/bin/sh\nif [ \"$1\" = --version ]; then {says}; exit; fi\n{rest}\n");
        crate::engine::tests::write_script(&program, script);
        let screen = "[screen]\napproval = []\nbusy = []\nchoosing = []\n";
        let head = format!("schema = 1\nid = \"old\"\nname = \"Old\"\ncommand = {:?}\n", program.display().to_string());
        std::fs::write(plugin.join("agent.toml"), format!("{head}{manifest}{screen}")).unwrap();
        program
    }

    /// Nothing asked for its version before, as in `duolo review`: the review asks, in its copy, where the project may
    /// ask for another release than the computer's.
    #[cfg(unix)]
    #[test]
    fn a_review_asks_which_release_runs_it_where_it_runs() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let home = dir.path().join("home");
        let rest = "if [ \"$1\" = --settings ]; then echo '[PASS] by command'; exit; fi\n\
                    end=$(printf %s \"$1\" | grep -o '\\[END OF REVIEW [0-9a-f]*\\]') || exit 5\n\
                    printf '[PASS] in a terminal\\n%s\\n' \"$end\" > DUOLO_CONCLUSION.md; cat";
        let manifest =
            "[start]\nprompt = \"argument\"\n[review]\nargs = [\"--settings\"]\nminimum_version = \"1.4.10\"\n";
        versioned_agent(&home, "cat .version 2>/dev/null || echo 1.5.0", rest, manifest);
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let task = engine.create_task(&project, "Export orders").unwrap();
        engine.set_reviewer(task, duolo_core::AgentKind("old".into())).unwrap();
        let review = reviewed(&mut engine, task);
        assert!(review.ok && review.output.contains("by command"), "{}", review.output);
        let worktree = engine.state().task(task).unwrap().worktree.clone();
        std::fs::write(worktree.join(".version"), "1.1.0").unwrap();
        let review = reviewed(&mut engine, task);
        assert!(review.ok && review.output.contains("in a terminal"), "{}", review.output);
        engine.shutdown();
    }

    /// The project's release counts, not the one known for the whole computer: the read-only command of a newer one is
    /// used, what an older one does instead is said while it runs, and one too old for Duolo doesn't review.
    #[cfg(unix)]
    #[test]
    fn a_review_goes_by_the_release_of_the_project() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let home = dir.path().join("home");
        let rest = "if [ \"$1\" = --settings ]; then echo '[PASS] by command'; exit; fi\n\
                    end=$(printf %s \"$1\" | grep -o '\\[END OF REVIEW [0-9a-f]*\\]') || exit 5\n\
                    while [ ! -e \"${0%/*}/go\" ]; do sleep 0.05; done\n\
                    printf '[PASS] in a terminal\\n%s\\n' \"$end\" > DUOLO_CONCLUSION.md; cat";
        let manifest = "minimum_version = \"1.1.0\"\n[start]\nprompt = \"argument\"\n\
                        [review]\nargs = [\"--settings\"]\nminimum_version = \"1.4.10\"\n";
        let program = versioned_agent(&home, "cat .version 2>/dev/null || echo 1.1.0", rest, manifest);
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let task = engine.create_task(&project, "Export orders").unwrap();
        let kind = duolo_core::AgentKind("old".into());
        engine.set_reviewer(task, kind.clone()).unwrap();
        engine.agents().get(&kind).unwrap().learn_version();
        assert_eq!(engine.agents().get(&kind).unwrap().version().as_deref(), Some("1.1.0"));
        let worktree = engine.state().task(task).unwrap().worktree.clone();
        let project_asks_for = |version: &str| std::fs::write(worktree.join(".version"), version).unwrap();

        project_asks_for("1.5.0");
        let review = reviewed(&mut engine, task);
        assert!(review.ok && review.output.contains("by command"), "{}", review.output);

        project_asks_for("1.2.0");
        engine.start_review(task).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while engine.review_only_reads(task).is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(engine.review_only_reads(task), Some(false));
        std::fs::write(program.with_file_name("go"), "").unwrap();
        while engine.poll_reviews().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let review = engine.state().task(task).unwrap().review.clone().unwrap();
        assert!(review.ok && review.output.contains("in a terminal"), "{}", review.output);

        project_asks_for("1.0.0");
        let review = reviewed(&mut engine, task);
        assert!(!review.ok && review.output.contains("1.0.0") && review.output.contains("1.1.0"), "{}", review.output);
        engine.shutdown();
    }

    /// The program declared for reviews (`dsh` where the terminal runs `dsh-tui`) has versions of its own: the agent's
    /// minimum isn't about it. Too old for its own, the terminal reviews.
    #[cfg(unix)]
    #[test]
    fn a_program_of_its_own_for_reviews_goes_by_its_own_version() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let home = dir.path().join("home");
        let core = dir.path().join("core");
        let put = |version: &str| {
            let script =
                format!("#!/bin/sh\n[ \"$1\" = --version ] && echo {version} && exit\necho '[PASS] by core'\n");
            std::fs::write(&core, script).unwrap();
            std::fs::set_permissions(&core, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        put("0.4.0");
        let rest = "end=$(printf %s \"$1\" | grep -o '\\[END OF REVIEW [0-9a-f]*\\]') || exit 5\n\
                    printf '[PASS] in a terminal\\n%s\\n' \"$end\" > DUOLO_CONCLUSION.md; cat";
        let manifest = format!(
            "minimum_version = \"1.1.0\"\n[start]\nprompt = \"argument\"\n\
             [review]\ncommand = {:?}\nargs = [\"-p\"]\nminimum_version = \"0.2.0\"\n",
            core.display().to_string()
        );
        versioned_agent(&home, "echo 1.5.0", rest, &manifest);
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let task = engine.create_task(&project, "Export orders").unwrap();
        engine.set_reviewer(task, duolo_core::AgentKind("old".into())).unwrap();
        let review = reviewed(&mut engine, task);
        assert!(review.ok && review.output.contains("by core"), "{}", review.output);
        std::fs::remove_file(&core).unwrap();
        put("0.1.0");
        let review = reviewed(&mut engine, task);
        assert!(review.ok && review.output.contains("in a terminal"), "{}", review.output);
        engine.shutdown();
    }

    /// A review command of the user's own for one agent isn't the agent: it isn't asked its version, which would start
    /// it once more, nor held to the agent's.
    #[cfg(unix)]
    #[test]
    fn a_review_command_of_the_users_own_is_only_run_to_review() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let home = dir.path().join("home");
        versioned_agent(&home, "echo 1.5.0", "cat", "minimum_version = \"1.1.0\"\n");
        let (own, runs) = (dir.path().join("my-review"), dir.path().join("runs"));
        let script = format!("#!/bin/sh\necho run >> '{}'\necho '[PASS] my-review 0.3.0'\n", runs.display());
        crate::engine::tests::write_script(&own, script);
        let config = format!("[agents.old]\nreview_command = [{:?}]\n", own.display().to_string());
        std::fs::write(home.join("config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let task = engine.create_task(&project, "Export orders").unwrap();
        let kind = duolo_core::AgentKind("old".into());
        engine.set_reviewer(task, kind.clone()).unwrap();
        assert_eq!(engine.review_programs(task, None), [own.display().to_string()]);
        let review = reviewed(&mut engine, task);
        assert!(review.ok && review.output.contains("my-review 0.3.0"), "{}", review.output);
        assert_eq!(std::fs::read_to_string(&runs).unwrap(), "run\n");
        engine.shutdown();
    }

    /// A terminal reviewer is started, and opened again, by the release its task's folder asks for: also when the one
    /// elsewhere is another, or when it couldn't say its version the first time.
    #[cfg(unix)]
    #[test]
    fn a_terminal_reviewer_goes_by_the_release_in_its_task() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let home = dir.path().join("home");
        let manifest = "[start]\nreview_args = [\"--plan\"]\nreview_until = \"2.0.0\"\n";
        let says = "[ -e .broken ] && exit 1; cat .version 2>/dev/null || echo 2.6.7";
        versioned_agent(&home, says, "cat", manifest);
        let engine = Mutex::new(Engine::open(Paths::at(&home)).unwrap());
        let lock = || engine.lock().unwrap();
        let task = lock().create_task(&project, "Export orders").unwrap();
        let kind = duolo_core::AgentKind("old".into());
        lock().set_reviewer(task, kind.clone()).unwrap();
        let folder = lock().state().task(task).unwrap().folder().to_path_buf();
        std::fs::write(folder.join(".version"), "1.19.6").unwrap();

        std::fs::write(folder.join(".broken"), "").unwrap();
        let refused = crate::ops::start_reviewer(&engine, task).unwrap_err();
        assert_eq!(refused.downcast_ref::<UserError>(), Some(&UserError::ReviewNotConfigured));
        std::fs::remove_file(folder.join(".broken")).unwrap();
        let reviewer = crate::ops::start_reviewer(&engine, task).unwrap();
        assert!(lock().is_running(reviewer));
        assert_eq!(lock().agents().get(&kind).unwrap().version().as_deref(), Some("2.6.7"), "elsewhere");

        // The project moves on; the launcher is the same file.
        lock().stop_agent(reviewer);
        std::fs::write(folder.join(".version"), "2.6.7").unwrap();
        let refused = crate::ops::start_agent(&engine, reviewer).unwrap_err();
        assert_eq!(refused.downcast_ref::<UserError>(), Some(&UserError::ReviewNotConfigured));
        lock().shutdown();
    }

    /// A small job asked for before any environment check: an agent too old for its command makes way for the next.
    #[cfg(unix)]
    #[test]
    fn a_small_job_goes_to_an_agent_new_enough_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        versioned_agent(&home, "echo 1.1.0", "exit 2", "[quick]\nargs = [\"--new\"]\nminimum_version = \"1.4.10\"\n");
        let next = home.join("agents/others");
        std::fs::create_dir_all(&next).unwrap();
        let manifest = "schema = 1\nid = \"others\"\nname = \"Others\"\ncommand = \"cat\"\n[quick]\nargs = [\"-\"]\n";
        std::fs::write(next.join("agent.toml"), manifest).unwrap();
        // Whatever this computer has installed.
        let (builtin, _) = duolo_agent::Registry::load(&Default::default(), dir.path());
        let missing = |p: &duolo_agent::Plugin| format!("[agents.{}]\ncommand = \"duolo-no-such-command\"\n", p.id());
        std::fs::write(home.join("config.toml"), builtin.iter().map(missing).collect::<String>()).unwrap();
        let engine = Mutex::new(Engine::open(Paths::at(&home)).unwrap());
        assert_eq!(crate::ops::quick_agent(&engine).unwrap().argv, ["cat", "-"]);
        versioned_agent(&home, "echo 1.5.0", "exit 2", "[quick]\nargs = [\"--new\"]\nminimum_version = \"1.4.10\"\n");
        assert_eq!(crate::ops::quick_agent(&engine).unwrap().argv[1], "--new");
    }

    /// The lock is let go while a reviewer is asked its version: another one picked meanwhile stays picked.
    #[cfg(unix)]
    #[test]
    fn a_reviewer_picked_while_another_starts_is_kept() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let home = dir.path().join("home");
        let says = "touch \"${0%/*}/asked\"; while [ ! -e \"${0%/*}/go\" ]; do sleep 0.05; done; echo 1.19.6";
        let program = versioned_agent(&home, says, "cat", "[start]\nreview_args = [\"--plan\"]\n");
        let other = home.join("agents/other");
        std::fs::create_dir_all(&other).unwrap();
        let manifest = "schema = 1\nid = \"other\"\nname = \"Other\"\ncommand = \"cat\"\n\
                        [start]\nprompt = \"paste\"\nreview_env = { READ_ONLY = \"1\" }\n";
        std::fs::write(other.join("agent.toml"), manifest).unwrap();
        let engine = Mutex::new(Engine::open(Paths::at(&home)).unwrap());
        let lock = || engine.lock().unwrap();
        let task = lock().create_task(&project, "Export orders").unwrap();
        lock().set_reviewer(task, duolo_core::AgentKind("old".into())).unwrap();
        let picked = duolo_core::AgentKind("other".into());
        let started = std::thread::scope(|scope| {
            let starting = scope.spawn(|| crate::ops::start_reviewer(&engine, task).unwrap());
            while !program.with_file_name("asked").exists() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            lock().set_reviewer(task, picked.clone()).unwrap();
            std::fs::write(program.with_file_name("go"), "").unwrap();
            starting.join().unwrap()
        });
        assert_eq!(lock().reviewer_of(task).unwrap(), picked);
        let kinds: Vec<_> = lock().state().task(task).unwrap().agents.iter().map(|a| (a.id, a.kind.clone())).collect();
        assert!(kinds.contains(&(started.agent, picked)) && kinds.len() == 2, "{kinds:?}");
        lock().shutdown();
    }

    /// A reviewer already in the task is opened again after an update that dropped what keeps it read-only: refused, as
    /// adding it would be, rather than started with an option it exits on.
    #[cfg(unix)]
    #[test]
    fn a_reviewer_updated_since_is_not_opened_again() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let home = dir.path().join("home");
        let manifest = "[start]\nreview_args = [\"--plan\"]\nreview_until = \"2.0.0\"\n";
        versioned_agent(&home, "echo 1.19.6", "cat", manifest);
        let engine = Mutex::new(Engine::open(Paths::at(&home)).unwrap());
        let lock = || engine.lock().unwrap();
        let task = lock().create_task(&project, "Export orders").unwrap();
        lock().set_reviewer(task, duolo_core::AgentKind("old".into())).unwrap();
        let reviewer = crate::ops::start_reviewer(&engine, task).unwrap();
        lock().stop_agent(reviewer);
        crate::ops::start_agent(&engine, reviewer).unwrap();
        lock().stop_agent(reviewer);
        versioned_agent(&home, "echo opencode 2.6.7", "exit 2", manifest);
        let refused = crate::ops::start_agent(&engine, reviewer).unwrap_err();
        assert_eq!(refused.downcast_ref::<UserError>(), Some(&UserError::ReviewNotConfigured));
        lock().shutdown();
    }

    /// Handed a running task before anything asked its version: asked first, as its version decides what it is started
    /// with.
    #[cfg(unix)]
    #[test]
    fn an_agent_taking_over_is_asked_its_version_first() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let home = dir.path().join("home");
        versioned_agent(&home, "echo 1.0.0", "cat", "[permissions]\n[permissions.since]\nauto = \"2.0.0\"\n");
        let engine = Mutex::new(Engine::open(Paths::at(&home)).unwrap());
        let lock = || engine.lock().unwrap();
        let task = lock().create_task(&project, "Export orders").unwrap();
        let writer = lock().writer_key(task).unwrap();
        crate::ops::start_agent(&engine, writer).unwrap();
        let kind = duolo_core::AgentKind("old".into());
        let version = || lock().agents().get(&kind).unwrap().version();
        assert_eq!(version(), None);
        let next = crate::ops::switch_writer(&engine, task, kind.clone(), "").unwrap();
        assert!(lock().is_running(next) && version().as_deref() == Some("1.0.0"));
        lock().shutdown();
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

    /// Waits until no send is being watched and no agent is at work (an agent that reports nothing looks at work
    /// while its screen still changes, and a message waits for that: `drops_input_now`).
    #[cfg(unix)]
    fn settle_sends(engine: &mut Engine) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let keys: Vec<AgentKey> = engine.sessions.keys().copied().collect();
            let working = keys.into_iter().any(|key| engine.agent_status(key) == AgentStatus::Running);
            if engine.live.submitting.is_empty() && !working {
                break;
            }
            assert!(Instant::now() < deadline, "a send is still watched, or an agent still works");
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

    /// A draft the user left in the input box doesn't hold a message back (a phone's, or Duolo's own): once they
    /// have stopped typing for a moment it goes after the draft and its Enter sends both, as in Orca.
    #[cfg(unix)]
    #[test]
    fn a_message_goes_after_the_users_draft() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.0);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        settle_sends(&mut engine);
        engine.write(key, b"draft ").unwrap();
        assert!(engine.input_held(key));
        // Just typed: it waits for them to stop, so a sentence being written isn't sent half-way.
        engine.submit(key, "from the phone").unwrap();
        assert_eq!(engine.queued_texts(key), Some(vec!["from the phone".to_string()]));
        assert!(engine.busy(), "looked at again once they stop");
        // Stopped a while ago: it goes after the draft.
        engine.live.held.get_mut(&key).unwrap().typed = Some(Instant::now() - TYPING_PAUSE);
        wait_screen(&mut engine, key, "SENT:draft from the phone");
        assert!(!engine.input_held(key));
        assert_eq!(engine.queued_texts(key), None);
        engine.shutdown();
    }

    /// The user edits the input box while Duolo waits to press Enter, by typing more or by pasting other text
    /// over it (from the terminal, the desktop or dictation), or by adding a new line: that Enter is not pressed over
    /// their typing; the next message goes after what the box holds and its Enter sends it all, as in Orca.
    #[cfg(unix)]
    #[test]
    fn the_next_message_goes_after_the_users_edit() {
        let goes_after = |edit: &str| {
            let (_dir, mut engine, key) = delayed_enter_agent(0.0);
            engine.start_agent(key).unwrap();
            wait_screen(&mut engine, key, "SENT:Export orders");
            settle_sends(&mut engine);
            engine.submit(key, "and Excel").unwrap();
            engine.submit(key, "and PDF").unwrap();
            match edit {
                "typed" => engine.write(key, b" more").unwrap(),
                "pasted" => engine.paste(key, "other text", false).unwrap(),
                // The new-line key ends with a carriage return too (Shift+Enter): still editing, not sending.
                _ => {
                    engine.write(key, b" more").unwrap();
                    engine.newline(key).unwrap();
                }
            }
            let deadline = Instant::now() + Duration::from_secs(30);
            while !screen(&engine, key).lines().any(|l| l.starts_with("SENT:") && l.contains("and PDF")) {
                engine.poll_events();
                assert!(Instant::now() < deadline, "{edit}: never sent: {}", screen(&engine, key));
                thread::sleep(Duration::from_millis(50));
            }
            let shown = screen(&engine, key);
            let sent: Vec<&str> = shown.lines().filter(|l| l.starts_with("SENT:")).collect();
            assert_eq!(sent.len(), 2, "{edit}: one Enter for it all, none over their typing: {shown}");
            assert!(sent[1].starts_with("SENT:and Excel") && sent[1].ends_with("and PDF"), "{edit}: {shown}");
            assert_eq!(engine.queued_texts(key), None);
            engine.shutdown();
        };
        // Each mostly waits: at once.
        thread::scope(|scope| {
            for edit in ["typed", "pasted", "a new line"] {
                scope.spawn(move || goes_after(edit));
            }
        });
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
        assert_eq!(keystrokes(b"\r", newline, false), Keystrokes::Send);
        assert_eq!(keystrokes(b"fix it\r", newline, false), Keystrokes::Send);
        assert_eq!(keystrokes(b"\x1b[13u", newline, false), Keystrokes::Send, "Kitty Enter");
        assert_eq!(keystrokes(b"\x1b[13;1u", newline, false), Keystrokes::Send, "Kitty plain Enter");
        assert_eq!(keystrokes(b"\x1b[13;2u", newline, false), Keystrokes::Edit, "Kitty Shift+Enter");
        assert_eq!(keystrokes(b"\x1b\r", newline, false), Keystrokes::Edit, "Shift+Enter");
        assert_eq!(keystrokes(b"a", newline, false), Keystrokes::Edit);
        assert_eq!(keystrokes(b"\x7f", newline, false), Keystrokes::Edit);
        assert_eq!(keystrokes(b"\x1b[200~text\x1b[201~", newline, false), Keystrokes::Edit);
        assert_eq!(keystrokes(b"\x03", newline, false), Keystrokes::Clear);
        assert_eq!(keystrokes(b"\x15", newline, false), Keystrokes::Edit, "text after the cursor stays");
        assert_eq!(keystrokes(b"\x1b[12;5R", newline, false), Keystrokes::Other, "where the cursor is");
        assert_eq!(keystrokes(b"\x1b[D", newline, false), Keystrokes::Other, "Left");
        assert_eq!(keystrokes(b"\x1b[A", newline, false), Keystrokes::Edit, "Up brings an earlier message");
        assert_eq!(keystrokes(b"\x1bOB", newline, false), Keystrokes::Edit, "Down in application mode");
        assert_eq!(keystrokes(b"\x1b[A\x1b[A", newline, true), Keystrokes::Other, "alt-screen wheel Up");
        assert_eq!(keystrokes(b"\x1bOB", newline, true), Keystrokes::Other, "alt-screen wheel Down");
        assert_eq!(keystrokes(b"\x1b[Z", newline, false), Keystrokes::Other, "Shift+Tab mode toggle");
        assert_eq!(keystrokes(b"\x0f", newline, false), Keystrokes::Other, "Ctrl+O toggle output");
        assert_eq!(keystrokes(b"\x0c", newline, false), Keystrokes::Other, "Ctrl+L redraw");
        assert_eq!(keystrokes(b"\x01\x05", newline, false), Keystrokes::Other, "Ctrl+A/E line motion");
        assert_eq!(keystrokes(b"\x1b[?0u", newline, false), Keystrokes::Other, "Kitty capability reply");
        assert_eq!(keystrokes(b"\x1bOq", newline, false), Keystrokes::Edit, "1 on the keypad");
        assert_eq!(keystrokes(b"\x1b[I", newline, false), Keystrokes::Other, "focus");
        assert_eq!(keystrokes(b"\x1b[1;5C", newline, false), Keystrokes::Other, "Ctrl+Right");
        assert_eq!(keystrokes(b"\x1bOH", newline, false), Keystrokes::Other, "Home in application mode");
        assert_eq!(keystrokes(b"\x1b[5~", newline, false), Keystrokes::Other, "Page Up");
        assert_eq!(keystrokes(b"\x1b[<64;10;5M\x1b[<64;10;5M", newline, false), Keystrokes::Other, "the wheel");
        assert_eq!(
            keystrokes(b"\x1b]11;rgb:0000/0000/0000\x1b\\", newline, false),
            Keystrokes::Other,
            "a color answer"
        );
        assert_eq!(keystrokes(b"\x1b[?1;2c", newline, false), Keystrokes::Other, "device attributes");
        assert_eq!(keystrokes(b"\x1b", newline, false), Keystrokes::Other, "Esc");
        assert_eq!(keystrokes(b"\x1b[3~", newline, false), Keystrokes::Edit, "Delete");
        assert_eq!(keystrokes(b"\x1b\x7f", newline, false), Keystrokes::Edit, "Alt+Backspace");
        assert_eq!(keystrokes(b"\x1bd", newline, false), Keystrokes::Edit, "Alt+D");
        assert_eq!(keystrokes(b"\x1b[Ca", newline, false), Keystrokes::Edit, "a key after an arrow");
        assert_eq!(keystrokes(b"\x1b[99;1u", newline, false), Keystrokes::Edit, "a key not known");
    }

    /// Wheel scrolling in an alternate-screen agent without mouse tracking emits Up/Down arrows and must not hold
    /// back later messages, while a real keyboard Up arrow still holds the input box.
    #[cfg(unix)]
    #[test]
    fn alt_screen_wheel_scroll_does_not_hold_messages() {
        let script = r#"stty raw -echo; printf '\033[?1049h\033[?2004h\033]7501;state=idle\033\\> '; cat"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        assert!(engine.session(key).unwrap().scrolls_with_arrows());
        engine.write_scroll(key, b"\x1b[A\x1b[A\x1b[A").unwrap();
        assert!(!engine.input_held(key), "alt-screen wheel scroll must not hold the input box");
        engine.submit(key, "fix the bug").unwrap();
        assert_eq!(engine.queued_messages(key), 0, "message delivered immediately");
        // Real keyboard Up arrow in the same alternate screen still recalls history and holds the input box.
        engine.write(key, b"\x1b[A").unwrap();
        assert!(engine.input_held(key), "keyboard Up arrow must still hold the input box");
        engine.shutdown();
    }

    /// Review findings handed back while the agent can't take them stay queued (not persisted as sent):
    /// cancelling clears them cleanly, and flushing sends them and only then marks them sent.
    #[cfg(unix)]
    #[test]
    fn review_findings_stay_queued_until_flushed_or_cleared() {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> '; cat"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        engine.live.closed.insert(key);

        let engine = Mutex::new(engine);
        crate::ops::send_findings(&engine, None, task, 1, None, None).unwrap();
        {
            let engine = engine.lock().unwrap();
            assert_eq!(engine.queued_messages(key), 1);
            assert!(engine.is_finding_queued(task, 1, 1));
            assert!(
                engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at.is_none(),
                "not marked sent while still queued"
            );
            assert!(engine.findings_to_send(task, 1, None).is_err(), "queued finding is not picked twice");
        }

        // Cancelling drops the queued message and returns the finding to unsent.
        engine.lock().unwrap().clear_queued(key).unwrap();
        {
            let engine = engine.lock().unwrap();
            assert_eq!(engine.queued_messages(key), 0);
            assert!(!engine.is_finding_queued(task, 1, 1));
            assert!(engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at.is_none());
            assert!(engine.findings_to_send(task, 1, None).is_ok());
        }

        // Handing back again, then the agent taking messages again flushes them and marks them sent.
        crate::ops::send_findings(&engine, None, task, 1, None, None).unwrap();
        engine.lock().unwrap().live.closed.remove(&key);
        engine.lock().unwrap().flush_queued(key).unwrap();
        {
            let mut engine = engine.lock().unwrap();
            assert_eq!(engine.queued_messages(key), 0);
            assert!(!engine.input_held(key));
            assert!(!engine.is_finding_queued(task, 1, 1));
            assert!(
                engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at.is_some(),
                "marked sent once actually delivered"
            );
            engine.shutdown();
        }
    }

    /// The agent starting to work does not release a held box, even right after an idle keystroke (it may be a
    /// background job, not the keys going: a half-written draft must not go with queued messages); "Send now" does.
    /// Typing while the agent is already working stays held across mid-turn working reports.
    #[cfg(unix)]
    #[test]
    fn working_reports_never_release_a_held_draft() {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> ';
            while c=$(dd bs=1 count=1 2>/dev/null) && [ -n "$c" ]; do
              if [ "$c" = "y" ]; then
                printf '\033]7501;state=working\033\\'
              elif [ "$c" = "w" ]; then
                printf '\033]7501;state=working\033\\'
              fi
            done"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }

        // Pressing "y" while idle triggers a turn (working report): the box stays held.
        let first = engine.session(key).unwrap().working_reports();
        engine.write(key, b"y").unwrap();
        assert!(engine.input_held(key));
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session(key).unwrap().working_reports() == first {
            assert!(Instant::now() < deadline, "working report did not arrive");
            thread::sleep(Duration::from_millis(50));
        }
        engine.poll_events();
        assert!(engine.input_held(key), "a turn starting is not the draft going");
        engine.flush_queued(key).unwrap();
        assert!(!engine.input_held(key), "Send now releases it");

        // Now the agent is already working: typing a draft stays held across another working report.
        let before = engine.session(key).unwrap().working_reports();
        engine.write(key, b"w").unwrap();
        assert!(engine.input_held(key));
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session(key).unwrap().working_reports() == before {
            assert!(Instant::now() < deadline, "second working report did not arrive");
            thread::sleep(Duration::from_millis(50));
        }
        engine.poll_events();
        assert!(engine.input_held(key), "mid-turn working report must not clear a draft typed while working");
        engine.shutdown();
    }

    /// A delayed `Reported::Working` from an earlier Enter submission must not clear a new draft typed right after
    /// Enter before the working report arrived.
    #[cfg(unix)]
    #[test]
    fn delayed_working_report_from_prior_submit_does_not_clear_new_draft() {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> ';
            while c=$(dd bs=1 count=1 2>/dev/null) && [ -n "$c" ]; do
              if [ "$c" = "w" ]; then
                printf '\033]7501;state=working\033\\'
              fi
            done"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        // Submit previous message via Enter (agent has not reported working yet).
        engine.write(key, b"\r").unwrap();
        assert!(!engine.input_held(key));
        // User immediately begins typing a new draft before the delayed working report arrives.
        let before = engine.session(key).unwrap().working_reports();
        engine.write(key, b"w").unwrap();
        assert!(engine.input_held(key));
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session(key).unwrap().working_reports() == before {
            assert!(Instant::now() < deadline, "delayed working report did not arrive");
            thread::sleep(Duration::from_millis(50));
        }
        engine.poll_events();
        assert!(engine.input_held(key), "delayed working report from prior submit must not clear the new draft");
        engine.shutdown();
    }

    /// When two batches of review findings share the same effective text (for example after a prompt hook),
    /// delivering the first batch confirms only the first batch and cancelling the second leaves it unsent.
    #[cfg(unix)]
    #[test]
    fn same_text_review_batches_confirm_one_at_a_time() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.0);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        settle_sends(&mut engine);
        let task = key.task;
        let output = "[ISSUES 2] two\n1. [P0] a.rs:1 — first\n2. [P0] b.rs:2 — second";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        // Both batches queue with the same rewritten text.
        engine.live.closed.insert(key);
        engine.send_findings_message(task, 1, &[1], "orig 1", "rewritten").unwrap();
        engine.send_findings_message(task, 1, &[2], "orig 2", "rewritten").unwrap();
        assert_eq!(engine.queued_messages(key), 2);
        engine.live.closed.remove(&key);
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.agent_status(key) != AgentStatus::Idle {
            assert!(Instant::now() < deadline, "did not settle to idle");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        // Flush delivers one message at a time (watches_submits is true for delayed_enter_agent).
        engine.flush_queued(key).unwrap();
        assert_eq!(engine.queued_messages(key), 1);
        // Cancel the second queued batch before its turn.
        engine.clear_queued(key).unwrap();
        assert_eq!(engine.queued_messages(key), 0);
        // Let the first batch's delayed Enter finish.
        wait_screen(&mut engine, key, "SENT:rewritten");
        let findings = &engine.state().task(task).unwrap().review.as_ref().unwrap().findings;
        assert!(findings[0].sent_at.is_some(), "first batch was delivered");
        assert!(findings[1].sent_at.is_none(), "second batch was cancelled and stays unsent");
        engine.shutdown();
    }

    /// For a delayed-Enter agent, review findings pasted into the terminal are not marked sent until Enter is
    /// actually pressed; if a dialog holds Enter or the user clears the box with Ctrl+C, they stay unsent.
    #[cfg(unix)]
    #[test]
    fn delayed_enter_finding_is_not_confirmed_before_enter() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.0);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        settle_sends(&mut engine);
        let task = key.task;
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        engine.send_findings_message(task, 1, &[1], "fix 1", "fix 1").unwrap();
        // Pasted into terminal, delayed Enter not pressed yet.
        assert!(engine.live.submitting.contains_key(&key));
        assert!(engine.is_finding_queued(task, 1, 1));
        assert!(
            engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at.is_none(),
            "not marked sent before Enter is pressed"
        );
        // User cancels with Ctrl+C before Enter fires.
        engine.write(key, b"\x03").unwrap();
        assert!(!engine.is_finding_queued(task, 1, 1));
        assert!(engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at.is_none());
        engine.shutdown();
    }

    /// Enter typed at an agent that ended before Duolo noticed sends nothing: the findings in its input box stay unsent.
    #[cfg(unix)]
    #[test]
    fn enter_at_an_agent_that_ended_confirms_no_findings() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.0);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        settle_sends(&mut engine);
        let task = key.task;
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        engine.send_findings_message(task, 1, &[1], "fix 1", "fix 1").unwrap();
        assert!(engine.live.submitting.contains_key(&key));
        engine.session_mut(key).unwrap().stop();
        for refused in [engine.write(key, b"\r"), engine.paste(key, "more\rtext", false)] {
            assert_eq!(refused.unwrap_err().downcast_ref::<UserError>(), Some(&UserError::AgentNotRunning));
        }
        let sent = |engine: &Engine| engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at;
        assert!(sent(&engine).is_none());
        // Then Duolo notices, and they can be handed over again.
        engine.poll_events();
        assert!(sent(&engine).is_none() && !engine.is_finding_queued(task, 1, 1));
        engine.shutdown();
    }

    /// When a queued message fails to write to the terminal, it stays in the queue with its pending findings and the
    /// error is returned to the caller instead of silently dropping the message.
    #[cfg(unix)]
    #[test]
    fn failed_pending_delivery_keeps_message_and_returns_error() {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> '; cat"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        engine.live.closed.insert(key);
        engine.send_findings_message(task, 1, &[1], "fix 1", "fix 1").unwrap();
        assert_eq!(engine.queued_messages(key), 1);
        // Stop the underlying session so delivering fails with AgentNotRunning.
        engine.stop_agent(key);
        let err = engine.deliver_pending(key).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::AgentNotRunning));
        assert_eq!(engine.queued_messages(key), 1, "failed message stays queued");
        assert!(engine.is_finding_queued(task, 1, 1));
        engine.clear_queued(key).unwrap();
        assert_eq!(engine.queued_messages(key), 0);
        assert!(!engine.is_finding_queued(task, 1, 1));
    }

    /// If persisting `sent_at` fails after delivery, the finding stays tracked and is retried on the next poll.
    #[cfg(unix)]
    #[test]
    fn failed_mark_findings_sent_retries_on_next_poll() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        // Make the state directory read-only so writing the temp file for state.json fails.
        let home = dir.path().join("home");
        let orig = std::fs::metadata(&home).unwrap().permissions();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o555)).unwrap();
        engine.persist_findings_sent(task, 1, vec![1]);
        assert!(engine.is_finding_queued(task, 1, 1), "still tracked while unsaved");
        assert!(engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at.is_none());
        // Restore permissions and poll: the retry persists `sent_at`.
        std::fs::set_permissions(&home, orig).unwrap();
        engine.poll_events();
        assert!(!engine.is_finding_queued(task, 1, 1));
        assert!(engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at.is_some());
        let _ = key;
    }

    /// Pushes a one-finding review round for `task`.
    fn one_finding(engine: &mut Engine, task: TaskId) {
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
    }

    fn sent_at(engine: &Engine, task: TaskId) -> Option<u64> {
        engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at
    }

    /// The user types several keys over Duolo's pasted findings before its Enter, then presses Enter: the findings
    /// are marked sent, not left waiting for good.
    #[cfg(unix)]
    #[test]
    fn typing_more_over_pasted_findings_keeps_them_tracked_until_enter() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.0);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        settle_sends(&mut engine);
        let task = key.task;
        one_finding(&mut engine, task);
        engine.send_findings_message(task, 1, &[1], "fix 1", "fix 1").unwrap();
        assert!(engine.live.submitting.contains_key(&key));
        engine.write(key, b"a").unwrap();
        engine.write(key, b"b").unwrap();
        assert!(engine.is_finding_queued(task, 1, 1));
        assert!(engine.live.held.get(&key).is_some_and(|h| h.unsent.is_some()), "the second key keeps the message");
        wait_screen(&mut engine, key, "> fix 1ab");
        engine.write(key, b"\r").unwrap();
        wait_screen(&mut engine, key, "SENT:fix 1ab");
        assert!(!engine.is_finding_queued(task, 1, 1));
        assert!(sent_at(&engine, task).is_some());
        engine.shutdown();
    }

    /// "Send now" while Duolo's own findings message sits in the box with its Enter held: that Enter is pressed and
    /// the findings are marked sent.
    #[cfg(unix)]
    #[test]
    fn send_now_presses_the_held_enter_of_duolos_own_message() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.0);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        settle_sends(&mut engine);
        let task = key.task;
        one_finding(&mut engine, task);
        engine.send_findings_message(task, 1, &[1], "fix 1", "fix 1").unwrap();
        // Its Enter could not be pressed (a dialog showed): left in the box.
        engine.hold_mine(key);
        assert!(engine.input_held(key));
        engine.flush_queued(key).unwrap();
        assert!(!engine.input_held(key));
        wait_screen(&mut engine, key, "SENT:fix 1");
        assert!(!engine.is_finding_queued(task, 1, 1));
        assert!(sent_at(&engine, task).is_some());
        engine.shutdown();
    }

    /// The next message while Duolo's own findings message sits in the box with its Enter held: it goes after it, as
    /// in Orca, and its Enter sends both; the findings ride on it and are marked sent once that Enter is pressed.
    #[cfg(unix)]
    #[test]
    fn the_next_message_takes_duolos_held_one_along() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.0);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        settle_sends(&mut engine);
        let task = key.task;
        one_finding(&mut engine, task);
        engine.send_findings_message(task, 1, &[1], "fix 1", "fix 1").unwrap();
        engine.hold_mine(key);
        engine.send_message(task, "And the import").unwrap();
        assert!(sent_at(&engine, task).is_none(), "not sent before the Enter is pressed");
        assert!(engine.is_finding_queued(task, 1, 1));
        wait_screen(&mut engine, key, "SENT:fix 1And the import");
        assert!(sent_at(&engine, task).is_some());
        assert_eq!(engine.queued_messages(key), 0);
        assert!(!engine.input_held(key));
        engine.shutdown();
    }

    /// A draft typed while the agent is idle stays held when the agent starts a turn on its own (a background job, a
    /// hook), even right after the keystroke: queued messages are not pasted onto it.
    #[cfg(unix)]
    #[test]
    fn a_late_turn_does_not_release_the_users_draft() {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> ';
            while c=$(dd bs=1 count=1 2>/dev/null) && [ -n "$c" ]; do
              if [ "$c" = "z" ]; then
                printf '\033]7501;state=working\033\\'
              fi
            done"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        engine.write(key, b"draft").unwrap();
        assert!(engine.input_held(key));
        // The agent starts a turn on its own (not through the user's keys).
        let before = engine.session(key).unwrap().working_reports();
        engine.session_mut(key).unwrap().write(b"z").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session(key).unwrap().working_reports() == before {
            assert!(Instant::now() < deadline, "working report did not arrive");
            thread::sleep(Duration::from_millis(50));
        }
        engine.poll_events();
        assert!(engine.input_held(key), "a late turn must not release the user's draft");
        engine.shutdown();
    }

    /// Messages taken off an agent carry their findings along as queued; a chat's message it never said it sent, and
    /// an Enter no longer due, did not go.
    #[test]
    fn findings_follow_the_messages_taken_off_an_agent() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        one_finding(&mut engine, task);
        let entry =
            |items: &[u32], delivery, state| PendingFindings { round: 1, items: items.to_vec(), delivery, state };
        engine.live.pending.insert(key, vec![Outgoing { delivery: Some(2), ..Outgoing::from("queued") }]);
        engine.live.pending_findings.insert(
            key,
            vec![
                entry(&[1], 1, FindingsDelivery::InChat),
                entry(&[2], 2, FindingsDelivery::Queued),
                entry(&[3], 3, FindingsDelivery::AwaitingEnter),
            ],
        );
        let next = AgentKey { task, agent: key.agent + 1 };
        engine.hand_over(key, Some(next));
        assert!(sent_at(&engine, task).is_none(), "not confirmed by the chat: not taken for sent");
        assert!(!engine.live.pending_findings.contains_key(&key));
        let moved = &engine.live.pending_findings[&next];
        assert_eq!(moved.len(), 1);
        assert_eq!((moved[0].items.as_slice(), moved[0].state), (&[2][..], FindingsDelivery::Queued));
        assert_eq!(engine.queued_texts(next), Some(vec!["queued".to_string()]));
    }

    /// A plain message that says the same as a findings message (a hook rewrote both alike) going does not confirm
    /// the findings: only the message carrying them does. Cancelling that one leaves them to hand back again.
    #[test]
    fn a_message_with_the_same_words_does_not_confirm_findings() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        one_finding(&mut engine, task);
        engine.start_agent(key).unwrap();
        let delivery = engine.new_delivery();
        let findings = PendingFindings { round: 1, items: vec![1], delivery, state: FindingsDelivery::Queued };
        engine.live.pending_findings.insert(key, vec![findings]);
        engine.live.pending.insert(key, vec![Outgoing { delivery: Some(delivery), ..Outgoing::from("fix") }]);
        engine.type_message(key, &Outgoing::from("fix")).unwrap();
        assert!(sent_at(&engine, task).is_none(), "the plain message is not the findings'");
        assert!(engine.is_finding_queued(task, 1, 1));
        engine.clear_queued(key).unwrap();
        assert!(sent_at(&engine, task).is_none());
        assert!(!engine.is_finding_queued(task, 1, 1), "can be handed back again");
        engine.shutdown();
    }

    /// Findings waiting on a chat that is gone, or on an Enter no longer due, can be handed back again.
    #[test]
    fn orphaned_findings_are_swept() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        one_finding(&mut engine, task);
        engine.live.pending_findings.insert(
            key,
            vec![PendingFindings { round: 1, items: vec![1], delivery: 1, state: FindingsDelivery::InChat }],
        );
        assert!(engine.is_finding_queued(task, 1, 1));
        engine.poll_events();
        assert!(!engine.is_finding_queued(task, 1, 1));
        assert!(engine.findings_to_send(task, 1, None).is_ok());
    }

    /// Round 1's findings delivered after round 2 was reviewed are marked sent in round 1, and while still waiting
    /// a later review does not list them as left as they are.
    #[test]
    fn findings_delivered_after_a_newer_round_count_for_their_round() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        one_finding(&mut engine, task);
        engine.live.pending_findings.insert(
            key,
            vec![PendingFindings { round: 1, items: vec![1], delivery: 1, state: FindingsDelivery::Queued }],
        );
        let output = "[ISSUES 1] one\n1. [P1] b.rs:2 — naming";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        let queued = engine.queued_findings(task);
        assert_eq!(queued.get(&1), Some(&HashSet::from([1])));
        engine.confirm_findings(key, Some(1));
        let first = engine.state().task(task).unwrap().earlier_reviews.iter().find(|r| r.round == 1).unwrap();
        assert!(first.findings[0].sent_at.is_some(), "marked in its own round");
    }

    /// A message waits while the agent has not yet reported working on an Enter just submitted: that report must
    /// not be taken for the new message's (its delayed Enter dropped, its findings marked sent).
    #[cfg(unix)]
    #[test]
    fn messages_wait_for_the_report_of_an_enter_just_submitted() {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> ';
            while c=$(dd bs=1 count=1 2>/dev/null) && [ -n "$c" ]; do
              if [ "$c" = "$(printf '\r')" ]; then
                sleep 1; printf '\033]7501;state=working\033\\'
              fi
            done"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        one_finding(&mut engine, task);
        engine.write(key, b"\r").unwrap();
        engine.send_findings_message(task, 1, &[1], "fixme", "fixme").unwrap();
        assert_eq!(engine.queued_messages(key), 1, "waits for the report of the Enter before it");
        assert!(sent_at(&engine, task).is_none());
        engine.shutdown();
    }

    /// Dictated words go as typing would: straight into the box and Enter, while the agent works too, never queued;
    /// only an agent waiting for an answer on screen gets no Enter (the words stay in its box).
    #[cfg(unix)]
    #[test]
    fn dictated_words_go_as_typed_and_never_answer_a_dialog() {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> ';
            while c=$(dd bs=1 count=1 2>/dev/null) && [ -n "$c" ]; do
              if [ "$c" = "$(printf '\r')" ]; then printf 'ENTER'
              elif [ "$c" = "w" ]; then printf '\033]7501;state=working\033\\'
              elif [ "$c" = "b" ]; then printf '\033]7501;state=blocked:kind=permission\033\\'
              elif [ "$c" = "q" ]; then printf 'got:q'
              fi
            done"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        // At work: typed in at once, as the user's own keys.
        engine.session_mut(key).unwrap().write(b"w").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.agent_status(key) != AgentStatus::Running {
            assert!(Instant::now() < deadline, "never working");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        let delay = engine.dictate(key, "q", None).unwrap().expect("a terminal");
        thread::sleep(delay);
        assert!(engine.press_enter_for_user(key).unwrap());
        assert_eq!(engine.queued_messages(key), 0);
        wait_screen(&mut engine, key, "got:qENTER");

        // Waiting for an answer: the words go in, the Enter does not.
        engine.session_mut(key).unwrap().write(b"b").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.agent_status(key) != AgentStatus::NeedsInput {
            assert!(Instant::now() < deadline, "never blocked");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        engine.dictate(key, "q", None).unwrap();
        assert!(!engine.press_enter_for_user(key).unwrap());
        thread::sleep(Duration::from_millis(300));
        assert_eq!(screen(&engine, key).matches("ENTER").count(), 1, "{}", screen(&engine, key));
        engine.shutdown();
    }

    /// An agent declared to keep messages typed while it works, busy on screen as it starts (no status reported, no
    /// bracketed paste yet): that is not a turn to type into, so a queued message waits for its input box.
    #[cfg(unix)]
    #[test]
    fn a_message_waits_for_the_input_box_of_an_agent_busy_as_it_starts() {
        let script = r#"stty raw -echo; i=0; while [ $i -lt 20 ]; do printf '\r%s loading (esc to interrupt)' $i;
            sleep 0.1; i=$((i+1)); done
            printf '\r\033[K\033[?2004h\033]7501;state=idle\033\\> '
            while c=$(dd bs=1 count=1 2>/dev/null) && [ -n "$c" ]; do
              if [ "$c" = "q" ]; then printf 'got:q'; fi
            done"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.agent_status(key) != AgentStatus::Running {
            assert!(Instant::now() < deadline, "never busy");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        engine.submit(key, "q").unwrap();
        // Well past the time a plain agent counts as ready, still loading.
        let until = Instant::now() + Duration::from_millis(1300);
        while Instant::now() < until {
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        assert!(!screen(&engine, key).contains("got:q"), "{}", screen(&engine, key));
        assert_eq!(engine.queued_texts(key), Some(vec!["q".to_string()]));
        wait_screen(&mut engine, key, "got:q");
        engine.shutdown();
    }

    /// Words dictated to an agent that has exited: said at once, not typed into a terminal nobody reads (whose
    /// paste would never count as written, keeping the caller waiting).
    #[cfg(unix)]
    #[test]
    fn dictation_to_an_exited_agent_says_it_isnt_running() {
        let (_dir, mut engine, project) = engine("printf '> '; exit 0");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session_mut(key).is_some_and(|s| s.poll_exit().is_none()) {
            assert!(Instant::now() < deadline, "never exited");
            thread::sleep(Duration::from_millis(50));
        }
        let err = engine.dictate(key, "q", None).unwrap_err();
        assert!(matches!(err.downcast_ref::<UserError>(), Some(UserError::AgentNotRunning)), "{err:?}");
        assert!(engine.dictation_written(key));
        engine.shutdown();
    }

    /// An agent at work that isn't declared to keep what is typed meanwhile would drop dictated words: they wait in
    /// the queue for the turn to end instead, and go then.
    #[cfg(unix)]
    #[test]
    fn dictation_waits_for_an_agent_that_drops_input_at_work() {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> ';
            while c=$(dd bs=1 count=1 2>/dev/null) && [ -n "$c" ]; do
              if [ "$c" = "$(printf '\r')" ]; then printf 'ENTER'
              elif [ "$c" = "w" ]; then printf '\033]7501;state=working\033\\'
              elif [ "$c" = "i" ]; then printf '\033]7501;state=idle\033\\'
              elif [ "$c" = "q" ]; then printf 'got:q'
              fi
            done"#;
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"sh\"\n\
             [start]\nargs = [\"-c\", {script:?}]\nprompt = \"paste\"\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\n"
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let opts = crate::TaskOptions { writer: Some(duolo_core::AgentKind("toy".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        engine.session_mut(key).unwrap().write(b"w").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.agent_status(key) != AgentStatus::Running {
            assert!(Instant::now() < deadline, "never working");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(engine.dictate(key, "q", None).unwrap(), None, "not typed into a turn it would drop it from");
        assert_eq!(engine.queued_texts(key), Some(vec!["q".to_string()]));
        assert!(!screen(&engine, key).contains("got:q"));
        // The turn ends: it goes.
        engine.session_mut(key).unwrap().write(b"i").unwrap();
        wait_screen(&mut engine, key, "got:q");
        engine.shutdown();
    }

    /// A message queued while the turn an Enter started gets going is typed once the agent says it works on it, not
    /// held until the whole turn is over (the agent takes messages mid-turn, as when one is sent then).
    #[cfg(unix)]
    #[test]
    fn a_queued_message_goes_while_the_agent_works() {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> ';
            while c=$(dd bs=1 count=1 2>/dev/null) && [ -n "$c" ]; do
              if [ "$c" = "$(printf '\r')" ]; then
                sleep 1; printf '\033]7501;state=working\033\\'
              elif [ "$c" = "q" ]; then printf 'got:q'
              fi
            done"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        engine.write(key, b"\r").unwrap();
        engine.submit(key, "q").unwrap();
        assert_eq!(engine.queued_messages(key), 1, "waits for the report of the Enter before it");
        let deadline = Instant::now() + Duration::from_secs(8);
        while engine.queued_messages(key) > 0 {
            assert!(Instant::now() < deadline, "still queued while it works");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(engine.agent_status(key), AgentStatus::Running, "delivered during the turn, not after it");
        wait_screen(&mut engine, key, "got:q");
        engine.shutdown();
    }

    /// A draft typed long after an Enter whose working report is still to come stays held when that late report
    /// arrives: it may be the earlier submission's, not the draft going.
    #[cfg(unix)]
    #[test]
    fn a_late_report_of_an_earlier_enter_does_not_release_a_draft() {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> ';
            while c=$(dd bs=1 count=1 2>/dev/null) && [ -n "$c" ]; do
              if [ "$c" = "z" ]; then
                printf '\033]7501;state=working\033\\'
              fi
            done"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        engine.write(key, b"\r").unwrap();
        // Past the time deliveries wait for it, still unreported.
        engine.live.enters.get_mut(&key).unwrap().waiting.back_mut().unwrap().1 =
            Instant::now() - AWAITING_WORKING_WINDOW;
        engine.poll_events();
        engine.write(key, b"d").unwrap();
        assert!(engine.input_held(key));
        let before = engine.session(key).unwrap().working_reports();
        engine.session_mut(key).unwrap().write(b"z").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session(key).unwrap().working_reports() == before {
            assert!(Instant::now() < deadline, "working report did not arrive");
            thread::sleep(Duration::from_millis(50));
        }
        engine.poll_events();
        assert!(engine.input_held(key), "the late report must not release the draft");
        engine.shutdown();
    }

    /// The late working report of the user's Enter goes to that Enter, not to Duolo's message pasted after it whose
    /// own Enter is still due: the message is not taken for sent and its findings still wait.
    #[cfg(unix)]
    #[test]
    fn a_late_report_of_an_earlier_enter_is_not_a_pasted_message_going() {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> ';
            while c=$(dd bs=1 count=1 2>/dev/null) && [ -n "$c" ]; do
              if [ "$c" = "z" ]; then
                printf '\033]7501;state=working\033\\'
              fi
            done"#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        one_finding(&mut engine, task);
        engine.write(key, b"\r").unwrap();
        // Duolo's findings pasted behind it, their Enter still due.
        let delivery = engine.new_delivery();
        let findings = PendingFindings { round: 1, items: vec![1], delivery, state: FindingsDelivery::AwaitingEnter };
        engine.live.pending_findings.insert(key, vec![findings]);
        let working = engine.session(key).unwrap().working_reports();
        let message = Outgoing { delivery: Some(delivery), ..Outgoing::from("fixme") };
        let mut submit = Submitting::new(message, None, Duration::from_secs(30), engine.session_id(key), working);
        submit.written = Some(Instant::now());
        engine.live.submitting.insert(key, submit);
        // The user's Enter is reported working on only now.
        engine.session_mut(key).unwrap().write(b"z").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session(key).unwrap().working_reports() == working {
            assert!(Instant::now() < deadline, "working report did not arrive");
            thread::sleep(Duration::from_millis(50));
        }
        engine.poll_events();
        assert!(engine.live.submitting.contains_key(&key), "its Enter is still due");
        assert!(sent_at(&engine, task).is_none());
        assert!(engine.is_finding_queued(task, 1, 1));
        engine.shutdown();
    }

    /// Findings handed to a fixer whose start failed wait for the prompt its next start gives (it carries them as its
    /// request): not marked sent, not swept meanwhile, and that start's prompt takes them along.
    #[test]
    fn findings_for_a_fixer_that_failed_to_start_wait_for_its_next_start() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        one_finding(&mut engine, task);
        engine.track_or_mark_findings(key, task, 1, &[1], "charges twice", false).unwrap();
        engine.poll_events();
        assert!(sent_at(&engine, task).is_none(), "not delivered");
        assert!(engine.is_finding_queued(task, 1, 1), "waiting for the next start");
        let id = engine.start_prompt_goes(key, StartPrompt::Later(FindingsDelivery::Queued));
        assert_eq!(engine.live.pending_findings[&key][0].delivery, id.unwrap(), "rides on that start's prompt");
        engine.start_prompt_goes(key, StartPrompt::Given);
        assert!(sent_at(&engine, task).is_some(), "given with the start: sent");
    }

    /// A fixer that failed to start and was replaced (the user switched to another agent): its findings no longer
    /// wait for it, and can be handed back to the new writer.
    #[test]
    fn findings_for_a_fixer_replaced_before_it_started_can_go_again() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        one_finding(&mut engine, task);
        engine.track_or_mark_findings(key, task, 1, &[1], "charges twice", false).unwrap();
        engine.poll_events();
        assert!(engine.is_finding_queued(task, 1, 1), "waiting for the fixer's next start");
        engine
            .update(|state| {
                state.task_mut(task).unwrap().agents[0].id = key.agent + 1;
                Ok(())
            })
            .unwrap();
        engine.poll_events();
        assert!(!engine.live.start_prompt.contains_key(&key));
        assert!(!engine.is_finding_queued(task, 1, 1), "no longer waiting");
        assert!(engine.findings_to_send(task, 1, None).is_ok(), "can go to the new writer");
    }

    /// A writer replaced while its start's prompt and Duolo's own notes still wait: those are its own, so they do
    /// not go to the successor, and the findings riding on them can be handed back again. The user's message goes on.
    #[test]
    fn a_replaced_writers_own_messages_stay_with_it() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        one_finding(&mut engine, task);
        let entry =
            |items: &[u32], delivery, state| PendingFindings { round: 1, items: items.to_vec(), delivery, state };
        engine.live.start_prompt.insert(key, 1);
        engine.live.own_queued.insert(2);
        engine.live.pending.insert(
            key,
            vec![
                Outgoing { delivery: Some(2), ..Outgoing::from("handoff") },
                Outgoing { delivery: Some(3), ..Outgoing::from("users") },
            ],
        );
        engine.live.pending_findings.insert(
            key,
            vec![
                entry(&[1], 1, FindingsDelivery::InChat),
                entry(&[2], 2, FindingsDelivery::Queued),
                entry(&[3], 3, FindingsDelivery::Queued),
            ],
        );
        let next = AgentKey { task, agent: key.agent + 1 };
        engine.hand_over(key, Some(next));
        assert!(!engine.live.start_prompt.contains_key(&key));
        assert!(!engine.live.pending_findings.contains_key(&key));
        assert_eq!(engine.queued_texts(next), Some(vec!["users".to_string()]));
        let moved = &engine.live.pending_findings[&next];
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].items, [3]);
        assert!(!engine.is_finding_queued(task, 1, 1) && !engine.is_finding_queued(task, 1, 2));
    }

    /// A start that picks the session up gives no prompt of its own: findings riding on the earlier start's prompt
    /// still waiting in the queue (taken off the process replaced) go with it, and a start that gives that prompt
    /// again does not queue it twice.
    #[test]
    fn a_start_prompt_still_queued_keeps_its_findings() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        one_finding(&mut engine, task);
        let id = engine.new_delivery();
        engine.live.start_prompt.insert(key, id);
        engine.live.own_queued.insert(id);
        engine.live.pending.insert(key, vec![Outgoing { delivery: Some(id), ..Outgoing::from("handoff") }]);
        let findings = PendingFindings { round: 1, items: vec![1], delivery: id, state: FindingsDelivery::Queued };
        engine.live.pending_findings.insert(key, vec![findings]);
        engine.start_prompt_goes(key, StartPrompt::None);
        engine.poll_events();
        assert!(engine.is_finding_queued(task, 1, 1), "still riding on the queued prompt");
        engine.live.start_prompt.insert(key, id);
        let again = engine.start_prompt_goes(key, StartPrompt::Later(FindingsDelivery::Queued));
        engine.queue_first(key, Outgoing { delivery: again, ..Outgoing::from("handoff") });
        assert_eq!(engine.queued_texts(key), Some(vec!["handoff".to_string()]), "given once");
        assert!(engine.is_finding_queued(task, 1, 1));
    }

    /// A fixer picking its session up again in the terminal (started again after failing) is given its handover
    /// note as the start's prompt: the findings ride on it until it is pasted and entered.
    #[test]
    fn findings_on_a_resumed_terminals_note_ride_on_it() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        one_finding(&mut engine, task);
        engine
            .update(|state| {
                let agent = state.task_mut(task).unwrap().agent_mut(key.agent).unwrap();
                agent.launched = true;
                agent.session = Some("0b0e2f1c-6a4e-4c8e-9f55-3f1f2b7c9d10".into());
                agent.resume_note = Some("You are back on this task. fix charges twice".into());
                Ok(())
            })
            .unwrap();
        engine.track_or_mark_findings(key, task, 1, &[1], "fix charges twice", false).unwrap();
        let id = engine.live.start_prompt[&key];
        engine.start_agent(key).unwrap();
        let queued = engine.live.pending.get(&key).cloned().unwrap_or_default();
        assert_eq!(queued.len(), 1, "{queued:?}");
        assert_eq!(queued[0].delivery, Some(id), "the note goes under the start's number");
        assert!(engine.is_finding_queued(task, 1, 1), "riding on the note");
        assert_eq!(engine.queued_messages(key), 0, "Duolo's own");
        engine.shutdown();
    }

    /// A start's prompt is Duolo's own wherever it waits (a chat's first message carried back here): not shown to
    /// the user as waiting, nor cancelled. One given again with the start itself does not go a second time.
    #[test]
    fn a_start_prompt_is_duolos_own_and_goes_once() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        let id = engine.start_prompt_goes(key, StartPrompt::Later(FindingsDelivery::InChat));
        engine.live.pending.insert(key, vec![Outgoing { delivery: id, ..Outgoing::from("handoff") }]);
        assert_eq!(engine.queued_messages(key), 0);
        engine.clear_queued(key).unwrap();
        assert_eq!(engine.queued_texts(key), Some(vec!["handoff".to_string()]), "not cancelled");
        engine.start_prompt_goes(key, StartPrompt::Given);
        assert_eq!(engine.queued_texts(key), None, "given with the start: its copy does not go again");
    }

    /// Findings sent to a blank task whose start fails, while an earlier start's prompt waits with findings of its
    /// own: the new ones are taken back, the earlier ones keep waiting.
    #[test]
    fn findings_of_a_failed_first_start_are_taken_back_alone() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let home = dir.path().join("home");
        std::fs::write(home.join("config.toml"), "[agents.claude]\ncommand = \"duolo-test-no-such-program\"\n")
            .unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        let output = "[ISSUES 2] two\n1. [P0] a.rs:1 — charges twice\n2. [P1] b.rs:2 — naming";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        engine.track_or_mark_findings(key, task, 1, &[2], "naming", false).unwrap();
        let start = engine.live.start_prompt[&key];
        assert!(engine.send_findings_message(task, 1, &[1], "fix it", "fix it").is_err());
        let left = &engine.live.pending_findings[&key];
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].items.as_slice(), left[0].delivery), (&[2][..], start));
        assert!(!engine.is_finding_queued(task, 1, 1), "can be handed back again");
        assert!(engine.is_finding_queued(task, 1, 2));
    }

    /// Once this process saves the marks, it goes by its own queues: findings just cancelled can be handed back
    /// before the next poll saves that.
    #[test]
    fn findings_cancelled_here_can_go_again_before_the_marks_are_saved() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        one_finding(&mut engine, task);
        let delivery = engine.new_delivery();
        let findings = PendingFindings { round: 1, items: vec![1], delivery, state: FindingsDelivery::Queued };
        engine.live.pending_findings.insert(key, vec![findings]);
        engine.live.pending.insert(key, vec![Outgoing { delivery: Some(delivery), ..Outgoing::from("fix") }]);
        engine.poll_events();
        engine.clear_queued(key).unwrap();
        assert!(!engine.is_finding_queued(task, 1, 1));
        assert!(engine.findings_to_send(task, 1, None).is_ok());
    }

    /// The round of a direct call is the current review's only: an earlier review is changed only by a late
    /// delivery.
    #[test]
    fn marking_sent_directly_changes_only_the_current_round() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        one_finding(&mut engine, task);
        let output = "[ISSUES 1] one\n1. [P1] b.rs:2 — naming";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        let first = |engine: &Engine| {
            engine.state().task(task).unwrap().earlier_reviews.iter().find(|r| r.round == 1).unwrap().findings[0]
                .sent_at
        };
        engine.mark_findings_sent(task, 1, &[1]).unwrap();
        assert!(first(&engine).is_none(), "an out-of-date round does not change an earlier review");
        engine.mark_findings_delivered(task, 1, &[1]).unwrap();
        assert!(first(&engine).is_some(), "a late delivery does");
    }

    /// Findings waiting in the desktop's queue are saved as such: another process (the command line) does not hand
    /// them back again; once they no longer wait, the mark goes. Marks left by an earlier run are cleared.
    #[test]
    fn findings_waiting_here_are_marked_for_other_processes() {
        let (dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        one_finding(&mut engine, task);
        let delivery = engine.new_delivery();
        let findings = PendingFindings { round: 1, items: vec![1], delivery, state: FindingsDelivery::Queued };
        engine.live.pending_findings.insert(key, vec![findings]);
        engine.live.pending.insert(key, vec![Outgoing { delivery: Some(delivery), ..Outgoing::from("fix") }]);
        engine.poll_events();
        let other = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        assert!(other.is_finding_queued(task, 1, 1), "seen as waiting from another process");
        assert!(other.findings_to_send(task, 1, None).is_err(), "not handed back again from there");
        drop(other);
        engine.clear_queued(key).unwrap();
        engine.poll_events();
        let other = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        assert!(!other.is_finding_queued(task, 1, 1), "no longer waiting");
        drop(other);
        // A mark an earlier run left (its queues are gone) is cleared by the next one.
        engine
            .update(|state| {
                state.task_mut(task).unwrap().review.as_mut().unwrap().findings[0].queued = true;
                Ok(())
            })
            .unwrap();
        engine.shutdown();
        let mut next = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        next.poll_events();
        assert!(!next.is_finding_queued(task, 1, 1));
    }

    /// A terminal agent that reports its state, for the tests of which Enter a working report answers: `z` makes it
    /// report working.
    #[cfg(unix)]
    fn reporting_agent() -> (tempfile::TempDir, Engine, TaskId, AgentKey) {
        let script = r#"stty raw -echo; printf '\033[?2004h\033]7501;state=idle\033\\> ';
            while c=$(dd bs=1 count=1 2>/dev/null) && [ -n "$c" ]; do
              if [ "$c" = "z" ]; then
                printf '\033]7501;state=working\033\\'
              fi
            done"#;
        let (dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        (dir, engine, task, key)
    }

    #[cfg(unix)]
    fn report_working(engine: &mut Engine, key: AgentKey) {
        let before = engine.session(key).unwrap().working_reports();
        engine.session_mut(key).unwrap().write(b"z").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session(key).unwrap().working_reports() == before {
            assert!(Instant::now() < deadline, "working report did not arrive");
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Duolo's message left in the box before its Enter (a dialog showed): a turn starting soon after, with nothing
    /// typed, is not it going (the user answered the dialog). It stays held and its findings unsent.
    #[cfg(unix)]
    #[test]
    fn a_turn_is_not_duolos_message_going_when_its_enter_was_never_pressed() {
        let (_dir, mut engine, task, key) = reporting_agent();
        one_finding(&mut engine, task);
        let delivery = engine.new_delivery();
        let findings = PendingFindings { round: 1, items: vec![1], delivery, state: FindingsDelivery::AwaitingEnter };
        engine.live.pending_findings.insert(key, vec![findings]);
        let message = Outgoing { delivery: Some(delivery), ..Outgoing::from("fixme") };
        let mut submit = Submitting::new(message, None, Duration::from_secs(30), engine.session_id(key), 0);
        submit.written = Some(Instant::now());
        engine.live.submitting.insert(key, submit);
        engine.hold_mine(key);
        report_working(&mut engine, key);
        engine.poll_events();
        assert!(engine.input_held(key), "still in the box");
        assert!(sent_at(&engine, task).is_none());
        assert!(engine.is_finding_queued(task, 1, 1));
        engine.shutdown();
    }

    /// Messages waiting out the time after an Enter keep whoever polls looking, so they go when it is up even with
    /// nothing else happening.
    #[cfg(unix)]
    #[test]
    fn messages_waiting_after_an_enter_keep_the_poller_looking() {
        let (_dir, mut engine, _task, key) = reporting_agent();
        let deadline = Instant::now() + Duration::from_secs(8);
        while engine.busy() {
            assert!(Instant::now() < deadline, "still settling");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        engine.note_terminal_submit(key);
        engine.live.pending.insert(key, vec![Outgoing::from("next")]);
        assert!(engine.busy(), "looked at again when the wait is up");
        engine.live.enters.get_mut(&key).unwrap().waiting.back_mut().unwrap().1 =
            Instant::now() - AWAITING_WORKING_WINDOW;
        assert!(!engine.busy());
        engine.shutdown();
    }

    /// An Enter that waited too long for its report gets none: a later Enter's report is not taken for it.
    #[cfg(unix)]
    #[test]
    fn an_expired_enter_is_not_answered_by_a_later_ones_report() {
        let (_dir, mut engine, _task, key) = reporting_agent();
        let old = engine.note_terminal_submit(key);
        engine.live.enters.get_mut(&key).unwrap().waiting.back_mut().unwrap().1 = Instant::now() - TURN_CLAIM_EXPIRY;
        let new = engine.note_terminal_submit(key);
        report_working(&mut engine, key);
        assert!(engine.turn_claimed(key, new), "the later Enter got its report");
        assert!(!engine.turn_claimed(key, old), "the expired one got none");
        engine.shutdown();
    }

    #[cfg(unix)]
    fn quitter() -> (tempfile::TempDir, Engine, TaskId, AgentKey) {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/quitter");
        std::fs::create_dir_all(&plugin).unwrap();
        let agent = dir.path().join("quitter.pl");
        let script = r#"$|=1; system("stty raw -echo"); print "\e[?2004h> ";
            while (sysread(STDIN, my $chunk, 4096)) { exit 0 if $chunk =~ /fixme/; print $chunk; }"#;
        std::fs::write(&agent, script).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"quitter\"\nname = \"Quitter\"\ncommand = \"perl\"\n\
             [start]\nargs = [{agent:?}]\nprompt = \"paste\"\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\n\
             [keys]\nsubmit_delay_ms = 400\n",
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let opts = crate::TaskOptions { writer: Some(duolo_core::AgentKind("quitter".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        (dir, engine, task, key)
    }

    /// A phone watching an agent's terminal: once the process exits, the watch is over (the session stays, for the
    /// desktop to show its last screen) and a new one is refused.
    #[cfg(unix)]
    #[test]
    fn a_watched_terminal_ends_with_its_process() {
        let (_dir, mut engine, task, key) = quitter();
        let (_, id, _) = engine.watch_terminal(task, Box::new(|_: &[u8]| {})).unwrap();
        assert!(engine.watched_terminal(key, id).is_some());
        engine.write(key, b"fixme").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session_mut(key).unwrap().poll_exit().is_none() {
            assert!(Instant::now() < deadline, "did not exit");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(engine.watched_terminal(key, id).is_none());
        assert!(engine.watch_terminal(task, Box::new(|_: &[u8]| {})).is_err());
        engine.shutdown();
    }

    /// A phone shows the terminal at its own size: the desktop's resizes are kept for later, typing on the desktop
    /// takes the desktop's size back, and the phone stopping to watch gives it back too.
    #[cfg(unix)]
    #[test]
    fn a_phone_shows_the_terminal_at_its_size_until_the_desktop_takes_it_back() {
        use duolo_pty::Size;
        let (_dir, mut engine, task, key) = quitter();
        engine.set_agent_size(key, Size::new(40, 120));
        let (_, id, _) = engine.watch_terminal(task, Box::new(|_: &[u8]| {})).unwrap();
        assert!(!engine.fit_to_phone(key, id + 99, Some(Size::new(30, 44))), "only a watch of this terminal");
        assert!(engine.fit_to_phone(key, id, Some(Size::new(30, 44))));
        assert!(engine.phone_fitted(key));
        assert_eq!(engine.watched_terminal(key, id), Some(Size::new(30, 44)));
        // The desktop's pane changed meanwhile: kept, not applied.
        engine.set_agent_size(key, Size::new(42, 130));
        assert_eq!(engine.watched_terminal(key, id), Some(Size::new(30, 44)));
        // Never more rows or columns than the desktop shows: a tall phone gets the desktop's rows, and a smaller pane
        // shrinks it.
        engine.fit_to_phone(key, id, Some(Size::new(60, 44)));
        assert_eq!(engine.watched_terminal(key, id), Some(Size::new(42, 44)));
        engine.set_agent_size(key, Size::new(36, 40));
        assert_eq!(engine.watched_terminal(key, id), Some(Size::new(36, 40)));
        engine.set_agent_size(key, Size::new(42, 130));
        engine.fit_to_phone(key, id, Some(Size::new(30, 44)));
        // The desktop answering the program isn't typing there; a key is.
        engine.typed_on_desktop(key, b"\x1b[12;40R");
        assert!(engine.phone_fitted(key));
        engine.typed_on_desktop(key, b"a");
        assert!(!engine.phone_fitted(key));
        assert_eq!(engine.watched_terminal(key, id), Some(Size::new(42, 130)));
        // The phone again, then gone.
        engine.fit_to_phone(key, id, Some(Size::new(30, 44)));
        engine.unwatch_terminal(key, id);
        assert!(!engine.phone_fitted(key));
        assert_eq!(engine.session_mut(key).unwrap().size(), Size::new(42, 130));
        engine.shutdown();
    }

    /// An agent that exits after the paste and before its delayed Enter: no Enter goes and the findings are unsent.
    #[cfg(unix)]
    #[test]
    fn an_agent_that_exits_before_its_enter_did_not_get_the_findings() {
        let (_dir, mut engine, task, key) = quitter();
        one_finding(&mut engine, task);
        engine.send_findings_message(task, 1, &[1], "fixme", "fixme").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session_mut(key).unwrap().poll_exit().is_none() {
            assert!(Instant::now() < deadline, "did not exit");
            thread::sleep(Duration::from_millis(20));
        }
        settle_sends(&mut engine);
        assert!(sent_at(&engine, task).is_none(), "no Enter reached it");
        assert!(!engine.is_finding_queued(task, 1, 1));
        engine.shutdown();
    }

    /// Duolo's message left in the box (its Enter held back) of an agent that exits: it did not go, the queue is no
    /// longer held for it, and its findings can be handed back again.
    #[cfg(unix)]
    #[test]
    fn a_held_message_of_an_agent_that_exits_did_not_go() {
        let (_dir, mut engine, task, key) = quitter();
        one_finding(&mut engine, task);
        engine.send_findings_message(task, 1, &[1], "fixme", "fixme").unwrap();
        engine.hold_mine(key);
        assert!(engine.input_held(key));
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.session_mut(key).unwrap().poll_exit().is_none() {
            assert!(Instant::now() < deadline, "did not exit");
            thread::sleep(Duration::from_millis(20));
        }
        engine.poll_events();
        assert!(!engine.input_held(key));
        assert!(sent_at(&engine, task).is_none());
        assert!(!engine.is_finding_queued(task, 1, 1));
        engine.shutdown();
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
    /// again is up, the message is left in the box. The next one doesn't wait for the user to send it: as in Orca,
    /// it goes after it once the window for the last Enter's report is over, and its Enter sends both.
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
        assert!(!screen(&engine, key).contains("SENT:"), "{}", screen(&engine, key));
        wait_screen(&mut engine, key, "SENT:Export ordersand PDF");
        let shown = screen(&engine, key);
        let sent: Vec<&str> = shown.lines().filter(|l| l.starts_with("SENT:")).collect();
        assert_eq!(sent, ["SENT:Export ordersand PDF"], "{shown}");
        assert_eq!(engine.queued_messages(key), 0);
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

    /// Claude Code reports working until its background commands end: its Stop hook says the turn is over, so the
    /// task doesn't look busy, and the next prompt makes it busy again.
    #[cfg(unix)]
    #[test]
    fn a_turn_over_with_commands_left_is_not_running() {
        let (_dir, mut engine, project) = engine("printf '\\033]7501;state=working\\007'; cat");
        let task = engine.create_task(&project, "Watch CI").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let until = |engine: &mut Engine, status: AgentStatus| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while engine.agent_status(key) != status {
                assert!(Instant::now() < deadline, "never {status:?}");
                engine.poll_events();
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        // Running is also what a start looks like: its own report has to be there, or the hook doesn't count.
        let deadline = Instant::now() + Duration::from_secs(10);
        while engine.sessions[&key].working_reports() == 0 {
            assert!(Instant::now() < deadline, "never reported working");
            std::thread::sleep(Duration::from_millis(20));
        }
        until(&mut engine, AgentStatus::Running);
        let hook = |engine: &Engine, event: &str| {
            std::fs::create_dir_all(engine.hook_dir(key)).unwrap();
            std::fs::write(engine.hook_dir(key).join("1.json"), event).unwrap();
        };
        hook(
            &engine,
            r#"{"hook_event_name":"Stop","background_tasks":[{"id":"b1","type":"shell","status":"running"}]}"#,
        );
        until(&mut engine, AgentStatus::Idle);
        hook(&engine, r#"{"hook_event_name":"UserPromptSubmit","prompt":"<task-notification>"}"#);
        until(&mut engine, AgentStatus::Running);
    }

    /// An agent that takes its account's folder as an option has it first, before what starts the session, in the
    /// terminal and in the command offered to run by hand; as the default account it starts as it always did.
    #[cfg(unix)]
    #[test]
    fn an_account_given_by_option_starts_the_agent_in_its_folder() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let agy = dir.path().join("agy");
        crate::engine::tests::write_script(
            &agy,
            "#!/bin/sh\necho \"file:${AGY_CLI_FORCE_FILE_TOKEN_STORAGE:-no} args:$*\"\ncat\n",
        );
        let config = format!("[agents.antigravity]\ncommand = {:?}\n", agy.display().to_string());
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        engine.set_hook_program(dir.path().join("hook"));
        duolo_core::process::remember(&agy.display().to_string(), &["--version".to_string()], "1.6.3");
        let kind = duolo_core::AgentKind("antigravity".into());
        let second = dir.path().join("home/accounts/antigravity/1");
        std::fs::create_dir_all(&second).unwrap();

        let opts = crate::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "file:no args:");
        assert!(!screen(&engine, key).contains("--gemini_dir"), "{}", screen(&engine, key));
        engine.stop_agent(key);

        engine.choose_account(&kind, &second.display().to_string()).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "file:1 args:--gemini_dir");
        assert!(second.join("config/hooks.json").is_file(), "its hooks are where it reads them");
        let line = engine.launch_line(key).unwrap();
        assert!(line.contains(&format!("--gemini_dir {}", second.display())), "{line}");
        engine.stop_agent(key);
    }

    #[cfg(unix)]
    fn waiting_account() -> (tempfile::TempDir, Engine, AgentKey, duolo_core::AgentKind, duolo_agent::Account) {
        let (dir, mut engine, project) = engine("cat");
        let kind = duolo_core::AgentKind("claude".into());
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let b = engine.new_account_dir(&kind).unwrap();
        let other = engine.accounts_of(&kind).unwrap().into_iter().find(|a| a.dir.as_ref() == Some(&b)).unwrap();
        engine.wait_for_quota(key, &kind, "", crate::Cause::RanOut, Default::default());
        (dir, engine, key, kind, other)
    }

    /// What is read for a wait counts only as long as things are as they were when it was started: each of these changes
    /// who may go on.
    #[cfg(unix)]
    #[test]
    fn what_was_read_before_a_change_starts_nothing() {
        use crate::Next::Back;
        fn own() -> duolo_agent::Account {
            duolo_agent::Account::default_account()
        }
        type Change = fn(&mut Engine, AgentKey, &duolo_core::AgentKind, &str);
        type After = fn(duolo_agent::Account) -> crate::Next;
        let changes: [(Change, After); 5] = [
            (|e, _, kind, b| e.pause_account(kind, b, true, &e.listed(kind)).unwrap(), |_| Back(vec![own()])),
            (|e, _, _, _| e.set_auto_switch_account(false).unwrap(), |_| Back(vec![own()])),
            (
                |e, _, kind, b| e.order_accounts(kind, vec![b.into(), String::new()], &e.listed(kind)).unwrap(),
                |b| Back(vec![b, own()]),
            ),
            (|e, _, kind, b| e.remove_account(kind, b).unwrap(), |_| Back(vec![own()])),
            (|e, _, kind, b| e.choose_account(kind, b).unwrap(), crate::Next::Now),
        ];
        for (at, (change, after)) in changes.into_iter().enumerate() {
            let (_dir, mut engine, key, kind, b) = waiting_account();
            engine.set_auto_switch_account(true).unwrap();
            let (read, before) = (engine.wait_check(key).unwrap(), engine.session_id(key));
            assert_eq!(read.next(), Back(vec![own(), b.clone()]));
            change(&mut engine, key, &kind, &b.id());
            assert!(!engine.quota_checked(&read, &[], crate::WaitStep::GoOn(b.clone())), "change {at}");
            assert_eq!((engine.session_id(key), engine.quota_wait(key.task).is_some()), (before, true));
            assert_eq!(engine.may_go_on(key), after(b), "change {at}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_reset_wakes_only_what_may_use_the_account() {
        let (_dir, mut engine, key, kind, b) = waiting_account();
        engine.pause_account(&kind, "", true, &engine.listed(&kind)).unwrap();
        engine.pause_account(&kind, &b.id(), true, &engine.listed(&kind)).unwrap();
        engine.limit_reset(&kind, &b.id());
        assert!(engine.quota_wait(key.task).is_some(), "all are left out: only the one it used goes on");
        engine.limit_reset(&kind, "");
        assert!(engine.quota_wait(key.task).is_none());
        assert_eq!(engine.started_account(key).as_deref(), Some(""));
    }

    #[cfg(unix)]
    fn default_usage(kind: &duolo_core::AgentKind, percent: f64) -> crate::usage::AccountUsage {
        crate::usage::AccountUsage {
            agent: kind.clone(),
            account: duolo_agent::Account::default_account(),
            name: String::new(),
            email: None,
            plan: None,
            renews_at: None,
            windows: vec![crate::UsageWindow { minutes: 300, percent, resets_at: None, model: None }],
            extra: None,
            reset_credits: None,
            checked_at: Some(1),
            problem: None,
        }
    }

    /// A reset used on the provider's page shows when the user has the usage read again. A reading that failed or still
    /// has a window used up wakes nothing.
    #[cfg(unix)]
    #[test]
    fn usage_read_again_wakes_what_waits_only_when_it_is_back() {
        let (_dir, engine, key, kind, _) = waiting_account();
        let before = engine.known_out();
        let engine = std::sync::Mutex::new(engine);
        let waits = || engine.lock().unwrap().quota_wait(key.task).is_some();
        let failed = crate::usage::AccountUsage {
            problem: Some(crate::usage::UsageProblem::Failed),
            ..default_usage(&kind, 0.0)
        };
        for not_back in [default_usage(&kind, 100.0), failed] {
            crate::ops::usage_read_again(&engine, &not_back, &before);
            assert!(waits(), "{not_back:?}");
        }
        let slow = crate::held::slow_calls();
        crate::ops::usage_read_again(&engine, &default_usage(&kind, 0.0), &before);
        assert!(!waits());
        assert_eq!(crate::held::slow_calls(), slow, "something slow ran under the engine's lock");
    }

    /// Another account takes longer to answer, and meanwhile an agent runs out of the one read first: that reading is from
    /// before, for an account not known to be out as well as for one out already.
    #[cfg(unix)]
    #[test]
    fn usage_read_before_an_account_ran_out_wakes_nothing() {
        for out_before in [false, true] {
            let (_dir, mut engine, key, kind, _) = waiting_account();
            engine.set_auto_switch_account(true).unwrap();
            if out_before {
                engine.ran_out(&kind, "", None);
            } else {
                engine.limit_reset(&kind, "");
            }
            let before = engine.known_out();
            engine.ran_out(&kind, "", None);
            if !out_before {
                engine.wait_for_quota(key, &kind, "", crate::Cause::RanOut, Default::default());
            }
            let session = engine.session_id(key);
            let engine = std::sync::Mutex::new(engine);
            crate::ops::usage_read_again(&engine, &default_usage(&kind, 20.0), &before);
            let engine = engine.lock().unwrap();
            assert!(engine.quota_wait(key.task).is_some(), "out before: {out_before}");
            assert_eq!(engine.session_id(key), session);
            assert!(engine.accounts.limits.is_out(&kind, ""), "switching still skips it");
        }
    }

    /// The account that ran out is removed, before or while waiting: it goes on with the one new tasks use, unless the
    /// user left that out of switching. Then they choose, and putting it back in is choosing too.
    #[cfg(unix)]
    #[test]
    fn a_removed_account_is_followed_by_the_chosen_one_unless_it_is_paused() {
        for (paused, pinned, early) in
            [(false, true, false), (false, false, false), (false, false, true), (true, false, false)]
        {
            let (_dir, mut engine, key, kind, b) = waiting_account();
            engine.user_took_over(key);
            engine.set_auto_switch_account(paused).unwrap();
            engine.pause_account(&kind, "", paused, &engine.listed(&kind)).unwrap();
            engine.set_task_account(key.task, pinned.then(|| b.id()).as_deref(), false, None).unwrap();
            engine.use_account(key, b.clone());
            if early {
                engine.remove_account(&kind, &b.id()).unwrap();
                engine.agent_failed(key, "rate_limit", "");
            } else {
                engine.wait_for_quota(key, &kind, &b.id(), crate::Cause::RanOut, Default::default());
                assert_eq!(engine.may_go_on(key), crate::Next::Back(vec![b.clone()]));
                engine.remove_account(&kind, &b.id()).unwrap();
            }
            let before = engine.session_id(key);
            engine.usage_back(key);
            if paused {
                assert!(engine.quota_wait(key.task).is_some_and(|w| w.needs_choice));
                assert_eq!(engine.session_id(key), before);
                engine.pause_account(&kind, "", false, &engine.listed(&kind)).unwrap();
                engine.usage_back(key);
            }
            assert!(engine.quota_wait(key.task).is_none());
            assert_eq!(engine.started_account(key).as_deref(), Some(""));
        }
    }

    /// Whatever the user changes, in whatever order, while an agent runs out, waits and fails to start: what goes on by
    /// itself is an account that is there, the task's own when it has one, and never one left out of switching unless
    /// the user chose it or nothing else is left.
    #[cfg(unix)]
    #[test]
    fn nothing_starts_by_itself_on_an_account_the_user_ruled_out() {
        for seed in 1..=4u64 {
            let (_dir, mut engine, key, kind, _) = waiting_account();
            let mut random = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut below = |n: usize| {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                usize::try_from(random % n as u64).unwrap()
            };
            // Read by the host while the user changes things.
            let mut reading: Option<crate::WaitCheck> = None;
            // What the user chose while it waited, until it goes on.
            let mut asked: Option<String> = None;
            let mut done = Vec::new();
            for _ in 0..250 {
                let all = engine.listed(&kind);
                let one = all[below(all.len())].id();
                let (before, used) = (engine.session_id(key), engine.used_account(key).id());
                reading = reading.or_else(|| engine.wait_check(key));
                let op = below(16);
                done.push((op, one.clone()));
                match op {
                    0..=2 => engine.pause_account(&kind, &one, op == 0, &all).unwrap(),
                    3 => engine.set_auto_switch_account(below(2) == 0).unwrap(),
                    4 => {
                        engine.choose_account(&kind, &one).unwrap();
                        asked = engine.quota_wait(key.task).map(|_| one);
                    }
                    5 => {
                        let pin = below(2) == 0;
                        engine.set_task_account(key.task, pin.then_some(one.as_str()), false, None).unwrap();
                        let next = if pin { one } else { engine.chosen_account(&kind).id() };
                        asked = engine.quota_wait(key.task).map(|_| next);
                    }
                    6 if all.len() > 1 => engine.remove_account(&kind, &one).unwrap(),
                    7 => engine.restore_accounts(&kind).unwrap(),
                    8 if all.len() < 4 => drop(engine.new_account_dir(&kind).unwrap()),
                    9 => drop(engine.agent_failed(key, "rate_limit", "")),
                    // Switched to one it may use, but it didn't start; later the window starts it.
                    10 => {
                        if !engine.account_note(&kind, &one).paused {
                            let to = all.iter().find(|a| a.id() == one).unwrap();
                            engine.stop_agent(key);
                            engine.retry_soon(key, &used, to);
                        }
                        continue;
                    }
                    11 if engine.start_after_switching(key).is_none() => continue,
                    11 => {}
                    _ => {
                        let Some(check) = reading.take() else {
                            engine.agent_failed(key, "rate_limit", "");
                            continue;
                        };
                        let step = match check.next() {
                            crate::Next::Back(accounts) => {
                                crate::WaitStep::GoOn(accounts[below(accounts.len())].clone())
                            }
                            crate::Next::Now(account) => crate::WaitStep::GoOn(account),
                            crate::Next::Choose => crate::WaitStep::Choose,
                        };
                        engine.quota_checked(&check, &[], step);
                    }
                }
                if engine.session_id(key) == before {
                    continue;
                }
                let (now, all) = (engine.used_account(key).id(), engine.listed(&kind));
                let chosen = asked.take().is_some_and(|id| id == now);
                let there = |id: &str| all.iter().any(|a| a.id() == id);
                let why = format!("seed {seed}: {used:?} -> {now:?} after {done:?}");
                assert!(there(&now), "gone: {why}");
                let pinned = engine.pinned_account(key).filter(|id| there(id));
                if let Some(pinned) = pinned {
                    assert_eq!(now, pinned, "not the task's own: {why}");
                    continue;
                }
                let paused = |id: &str| engine.account_note(&kind, id).paused;
                let switches = engine.auto_switch_account() == Some(true);
                if paused(&now) && !chosen {
                    let none_left = !switches || all.iter().all(|a| paused(&a.id()));
                    assert!(now == used && none_left, "left out: {why}");
                }
                if !switches && now != used && !chosen && op != 11 {
                    assert!(!there(&used), "switching is off: {why}");
                }
            }
            engine.stop_agent(key);
        }
    }

    /// A start that failed is tried again with what the user has by then.
    #[cfg(unix)]
    #[test]
    fn a_failed_start_follows_what_the_user_changed() {
        type Change = fn(&mut Engine, AgentKey, &duolo_core::AgentKind, &str);
        let same: Change = |_, _, _, _| {};
        let removed: Change = |e, _, kind, b| e.remove_account(kind, b).unwrap();
        let paused: Change = |e, _, kind, b| e.pause_account(kind, b, true, &e.listed(kind)).unwrap();
        let pinned: Change = |e, key, _, _| e.set_task_account(key.task, Some(""), false, None).unwrap();
        // As after a switch by itself, which makes it the one new tasks use.
        let chosen_and_paused: Change = |e, _, kind, b| {
            e.choose_account(kind, b).unwrap();
            e.pause_account(kind, b, true, &e.listed(kind)).unwrap();
        };
        let none_left: Change = |e, _, kind, b| {
            e.remove_account(kind, b).unwrap();
            e.pause_account(kind, "", true, &e.listed(kind)).unwrap();
        };
        for (change, to) in [(same, None), (removed, Some("")), (paused, Some("")), (pinned, Some(""))] {
            let (_dir, mut engine, key, kind, b) = waiting_account();
            engine.retry_soon(key, "", &b);
            change(&mut engine, key, &kind, &b.id());
            engine.retry_restarts();
            assert_eq!(engine.started_account(key).unwrap(), to.map_or(b.id(), str::to_string));
        }
        for change in [chosen_and_paused, none_left] {
            let (_dir, mut engine, key, kind, b) = waiting_account();
            engine.retry_soon(key, "", &b);
            change(&mut engine, key, &kind, &b.id());
            let before = engine.session_id(key);
            engine.retry_restarts();
            assert_eq!(engine.session_id(key), before);
            assert!(engine.restart_failed(key.task).is_some(), "left to the user");
        }
        // Left out already when the user asked for it.
        let (_dir, mut engine, key, kind, b) = waiting_account();
        engine.pause_account(&kind, &b.id(), true, &engine.listed(&kind)).unwrap();
        engine.retry_soon(key, "", &b);
        engine.retry_restarts();
        assert_eq!(engine.started_account(key).unwrap(), b.id());
    }

    /// The window starts the agent of the task on screen as soon as it isn't running, also right after switching
    /// accounts failed: that start is the switch tried again. One that fails is still tried once more, then said; one
    /// that works is told to go on.
    #[cfg(unix)]
    #[test]
    fn the_window_starting_an_agent_goes_on_with_the_switch() {
        for after_it_was_said in [false, true] {
            let (dir, mut engine, key, _, b) = waiting_account();
            engine.user_took_over(key);
            engine.set_auto_switch_account(true).unwrap();
            let path = dir.path().join("home/config.toml");
            let config = std::fs::read_to_string(&path).unwrap();
            let runs = |engine: &mut Engine, program: &str| {
                std::fs::write(&path, config.replace("\"sh\"", program)).unwrap();
                let config = duolo_core::Config::load(&path).unwrap();
                engine.agents = duolo_agent::Registry::load(&config, dir.path()).0;
            };
            // Its command is gone for a moment.
            runs(&mut engine, "\"/no-such-folder/sh\"");
            assert!(engine.agent_failed(key, "rate_limit", ""));
            assert!(!engine.is_running(key));
            engine.start_agent(key).unwrap_err();
            assert!(engine.restart_failed(key.task).is_none(), "still to be tried once more");
            if after_it_was_said {
                engine.retry_soon(key, "", &b);
                engine.retry_restarts();
                assert!(engine.restart_failed(key.task).is_some(), "said in the task");
                engine.start_agent(key).unwrap_err();
                assert!(engine.restart_failed(key.task).is_some(), "the user can still try again");
            }
            runs(&mut engine, "\"sh\"");
            engine.start_agent(key).unwrap();
            assert_eq!(engine.started_account(key).unwrap(), b.id());
            assert!(engine.restart_failed(key.task).is_none());
            let said = |e: &TaskEvent| matches!(e.kind, EventKind::AccountSwitched { resumed: true, .. });
            assert!(engine.events_since(key.task, 0).unwrap().iter().any(said));
            let told = duolo_core::t("account.continue");
            assert_eq!(engine.live.pending[&key].iter().filter(|m| m.text.contains(&told)).count(), 1);
        }
    }

    /// It couldn't start after switching, and all that is left are accounts the user left out of switching: opening the
    /// task starts nothing, and only their own word does.
    #[cfg(unix)]
    #[test]
    fn the_window_starts_nothing_on_an_account_left_to_the_user() {
        for said in [false, true] {
            let (_dir, mut engine, key, kind, b) = waiting_account();
            engine.stop_agent(key);
            engine.retry_soon(key, "", &b);
            engine.remove_account(&kind, &b.id()).unwrap();
            engine.pause_account(&kind, "", true, &engine.listed(&kind)).unwrap();
            if said {
                engine.retry_restarts();
                assert!(engine.restart_failed(key.task).is_some());
            }
            let err = engine.start_agent(key).unwrap_err();
            assert!(
                matches!(err.downcast_ref(), Some(UserError::ChooseAccount { agent }) if agent == "Claude"),
                "{err}"
            );
            assert!(!engine.is_running(key));
            engine.retry_restarts();
            assert!(engine.restart_failed(key.task).is_some(), "still left to the user");
            engine.restart_agent(key.task).unwrap();
            assert_eq!(engine.started_account(key).as_deref(), Some(""));
            engine.stop_agent(key);
        }
    }

    /// The new account's agent runs, only the state can't be saved: it is told to go on, the switch is said, and it isn't
    /// started again over the one that runs.
    #[cfg(unix)]
    #[test]
    fn a_switch_that_cannot_be_saved_is_still_one() {
        let (dir, mut engine, key, _, b) = waiting_account();
        engine.user_took_over(key);
        engine.set_auto_switch_account(true).unwrap();
        // So that this start has something to save.
        engine
            .update(|state| {
                state.task_mut(key.task).unwrap().agent_mut(key.agent).unwrap().resume_note =
                    Some("Look at git".into());
                Ok(())
            })
            .unwrap();
        let state = dir.path().join("home/state.json");
        std::fs::remove_file(&state).unwrap();
        std::fs::create_dir(&state).unwrap();
        assert!(engine.agent_failed(key, "rate_limit", ""));
        assert_eq!(engine.started_account(key).unwrap(), b.id());
        assert!(!engine.accounts.limits.busy(key), "nothing left to try again");
        let told = duolo_core::t("account.continue");
        assert!(engine.live.pending[&key].iter().any(|m| m.text.contains(&told)));
        let said = |e: &TaskEvent| matches!(e.kind, EventKind::AccountSwitched { resumed: true, .. });
        assert!(engine.events_since(key.task, 0).unwrap().iter().any(said));
        engine.stop_agent(key);
    }

    /// The user chooses an account in the seconds before a failed start is tried again: it goes on from the account that
    /// ran out, told so, as when they choose while it waits.
    #[cfg(unix)]
    #[test]
    fn an_account_chosen_before_the_new_try_is_said_as_a_switch() {
        let (_dir, mut engine, key, kind, b) = waiting_account();
        let c = engine.new_account_dir(&kind).unwrap().display().to_string();
        engine.stop_agent(key);
        engine.retry_soon(key, "", &b);
        engine.set_task_account(key.task, Some(&c), true, None).unwrap();
        assert_eq!(engine.started_account(key).as_deref(), Some(c.as_str()));
        let said = engine.events_since(key.task, 0).unwrap().into_iter().find_map(|e| match e.kind {
            EventKind::AccountSwitched { from, to, resumed: true, .. } => Some((from, to)),
            _ => None,
        });
        assert_eq!(said, Some((String::new(), crate::accounts::account_token(&c))));
        let told = duolo_core::t("account.continue");
        assert!(engine.live.pending[&key].iter().any(|m| m.text.contains(&told)));
        engine.stop_agent(key);
    }

    /// A subagent's session goes on again: the main one that ran out still waits.
    #[cfg(unix)]
    #[test]
    fn usage_is_back_only_when_every_session_that_ran_out_goes_on() {
        let (_dir, mut engine, key, _, _) = waiting_account();
        engine.user_took_over(key);
        engine.set_auto_switch_account(false).unwrap();
        engine.agent_failed(key, "rate_limit", "ses_main");
        engine.goes_on_itself(key, "ses_child");
        assert!(engine.quota_wait(key.task).is_some(), "it never ran out");
        engine.agent_failed(key, "rate_limit", "ses_child");
        engine.goes_on_itself(key, "ses_child");
        assert!(engine.quota_wait(key.task).is_some());
        engine.goes_on_itself(key, "ses_main");
        assert!(engine.quota_wait(key.task).is_none());
    }

    /// The agent runs although the state can't be saved: it still gets what it was started for, and the user the error.
    #[cfg(unix)]
    #[test]
    fn an_agent_whose_start_cannot_be_saved_still_gets_its_prompt() {
        let (dir, mut engine, project) =
            engine_with("cat", "[agents.muse]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]");
        let opts = crate::TaskOptions { writer: Some(duolo_core::AgentKind("muse".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let state = dir.path().join("home/state.json");
        std::fs::remove_file(&state).unwrap();
        std::fs::create_dir(&state).unwrap();
        assert!(engine.spawn(key, false).is_err());
        assert!(engine.is_running(key));
        assert!(engine.live.pending[&key].iter().any(|m| m.text.contains("Export orders")));
        assert!(engine.session_id(key).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn retry_batch_recovers() {
        let (_dir, mut engine, project) =
            engine_with("cat", "[agents.opencode]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]");
        let opts = crate::TaskOptions { writer: Some(duolo_core::AgentKind("opencode".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let before = engine.session_id(key);
        let hooks = engine.hook_dir(key);
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("1.json"), r#"{"hook_event_name":"StopFailure","error":"account_rate_limit"}"#)
            .unwrap();
        std::fs::write(hooks.join("2.json"), r#"{"hook_event_name":"UsageBack"}"#).unwrap();
        engine.poll_hooks();
        assert!(!engine.take_quota_limits().is_empty());
        assert!(engine.quota_wait(task).is_none());
        assert_eq!(engine.session_id(key), before);
    }

    /// Antigravity's failed turns don't say why: the account is switched only once its usage, read by the host, says it
    /// ran out, and not when the agent was started again meanwhile.
    #[cfg(unix)]
    #[test]
    fn a_failed_turn_switches_only_on_confirmed_exhaustion_and_ignores_a_stale_failure_after_submit() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let agy = dir.path().join("agy");
        crate::engine::tests::write_script(&agy, "#!/bin/sh\necho \"args:$*\"\ncat\n");
        let config = format!("[agents.antigravity]\ncommand = {:?}\n", agy.display().to_string());
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        engine.set_hook_program(dir.path().join("hook"));
        duolo_core::process::remember(&agy.display().to_string(), &["--version".to_string()], "1.6.3");
        let kind = duolo_core::AgentKind("antigravity".into());
        let second = dir.path().join("home/accounts/antigravity/1");
        std::fs::create_dir_all(&second).unwrap();
        let opts = crate::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "args:");
        let fail = |engine: &mut Engine| {
            let event = r#"{"hookEventName":"Stop","conversationId":"r","rootConversationId":"r","terminationReason":"ERROR","error":"words","modelName":"gemini-4-neon-high"}"#;
            std::fs::write(engine.hook_dir(key).join("1.json"), event).unwrap();
            engine.poll_events();
            engine.limit_checks()
        };
        let checks = fail(&mut engine);
        assert_eq!((checks.len(), checks[0].model.as_str()), (1, "gemini-4-neon-high"));
        engine.limit_checked(&checks[0], None);
        assert!(
            engine.limit_checks().is_empty() && engine.chosen_account_id(&kind).is_empty(),
            "something else failed"
        );

        // A new user request cancels the earlier failure, even with the same account and process.
        let stale = fail(&mut engine);
        let before = engine.session_id(key);
        engine.submit(key, "Also export receipts").unwrap();
        engine.limit_checked(&stale[0], Some(None));
        assert_eq!(engine.session_id(key), before);
        assert!(engine.chosen_account_id(&kind).is_empty());

        // Another turn failed while the usage was read: only what is read for that one counts.
        let old = fail(&mut engine);
        let new = fail(&mut engine);
        engine.limit_checked(&old[0], Some(None));
        assert_eq!(engine.limit_checks(), new);
        assert!(engine.chosen_account_id(&kind).is_empty());
        engine.limit_checked(&new[0], Some(Some(duolo_core::text::now_secs() + 600)));
        assert_eq!(engine.chosen_account_id(&kind), second.display().to_string());
        wait_screen(&mut engine, key, &format!("--gemini_dir {}", second.display()));

        // The other one ran out as well: waits for either, of that model.
        let checks = fail(&mut engine);
        let soon = duolo_core::text::now_secs() + 300;
        engine.limit_checked(&checks[0], Some(Some(soon)));
        let wait = engine.quota_wait(task).unwrap();
        assert_eq!(wait.model, "gemini-4-neon-high");
        assert!(matches!(engine.may_go_on(key), crate::Next::Back(accounts) if accounts.len() == 2));
        assert_eq!(wait.until, Some(soon), "the earliest of both, with what was just read");
        let said = engine.poll_events().into_iter().find_map(|e| match e.kind {
            EventKind::NoAccountLeft { resets_at, .. } => resets_at,
            _ => None,
        });
        assert_eq!(said, Some(soon * 1000));
        // It tried again by itself and goes on: not started again, and the account isn't skipped any more.
        engine.goes_on_itself(key, "");
        assert!(engine.quota_wait(task).is_none() && engine.is_running(key));
        assert_eq!(engine.accounts.limits.back_at(&kind, &second.display().to_string()), None);
        engine.stop_agent(key);
    }

    /// An agent that keeps each account's conversations apart goes on in a new session with a handoff, not with a
    /// session the other account can't open.
    #[cfg(unix)]
    #[test]
    fn switching_to_an_account_with_conversations_of_its_own_starts_a_new_session() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let opencode = dir.path().join("opencode");
        crate::engine::tests::write_script(&opencode, "#!/bin/sh\necho \"db:${OPENCODE_DB:-none} args:$*\"\ncat\n");
        let command = opencode.display().to_string();
        let config = format!("[agents.opencode]\ncommand = {command:?}\n");
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let start = |version: &str| {
            duolo_core::process::remember(&command, &["--version".to_string()], version);
            let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
            engine.set_agent_home(dir.path().join("user-home"));
            engine
        };
        let kind = duolo_core::AgentKind("opencode".into());
        let second = dir.path().join("home/accounts/opencode/1");
        std::fs::create_dir_all(&second).unwrap();
        for (version, shared) in [("1.19.6", true), ("2.0.0", false)] {
            let mut engine = start(version);
            engine.choose_account(&kind, "").unwrap();
            let opts = crate::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
            let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
            let key = engine.writer_key(task).unwrap();
            engine.start_agent(key).unwrap();
            wait_screen(&mut engine, key, "db:none");
            if shared {
                // Its session isn't found yet: started again it would get its request once more, so it is left alone.
                engine.choose_account(&kind, &second.display().to_string()).unwrap();
                let refused = follow(&mut engine, task, &second.display().to_string()).unwrap_err();
                let refused = refused.downcast_ref::<duolo_core::UserError>();
                assert!(matches!(refused, Some(duolo_core::UserError::WouldStartOver { .. })), "{refused:?}");
                assert_eq!(engine.started_account(key), Some(String::new()));
                engine.choose_account(&kind, "").unwrap();
            }
            engine.set_session(key, "ses_first".into());
            // Asked for when switching back to it, and not said yet; started by a Duolo that didn't note the account.
            let note = format!("You are back on this task.{}add a header", crate::handoff::REQUEST_INTRO);
            let old = |state: &mut duolo_core::State| {
                let agent = state.task_mut(task).unwrap().agent_mut(key.agent).unwrap();
                (agent.resume_note, agent.session_account) = (Some(note), None);
                Ok(())
            };
            engine.update(old).unwrap();
            engine.agent_failed(key, "account_rate_limit", "");
            assert_eq!(engine.chosen_account_id(&kind), second.display().to_string());
            wait_screen(&mut engine, key, if shared { "opencode.db" } else { "new session" });
            let shown = screen(&engine, key);
            let agent = engine.state().task(task).unwrap().agent(key.agent).unwrap().clone();
            assert_eq!(shown.contains("--session ses_first"), shared, "{shown}");
            assert_eq!(agent.session.is_some(), shared);
            let request = format!("{}add a header", crate::handoff::REQUEST_INTRO);
            assert_eq!(agent.prompt.is_some_and(|p| p.ends_with(&request)), !shared, "its request goes along");
            let digest = engine.digest(task).switched.unwrap();
            assert_eq!((digest.fresh, digest.apart), (false, !shared), "said as a new session");
            engine.live.home = duolo_agent::Home::With(vec![("HOME".into(), dir.path().join("user-home").into())]);
            let home = engine.home_of(key);
            // Asked to follow the account chosen now: the same session, or again a new one with a handoff.
            engine.choose_account(&kind, "").unwrap();
            follow(&mut engine, task, "").unwrap();
            assert_eq!(engine.started_account(key), Some(String::new()));
            wait_screen(&mut engine, key, if shared { "db:none" } else { "new session" });
            engine.use_account(key, engine.account_to_use(key).unwrap());
            assert_ne!(engine.home_of(key), home, "its data is in the account it starts with, before it has started");
            assert_eq!(agent.session_account, (!shared).then(|| second.display().to_string()));
            engine.stop_agent(key);
            engine.shutdown();
        }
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
        engine.agent_failed(key, "unrelated", "");
        assert!(engine.take_quota_limits().is_empty());
        engine.agent_failed(key, "rate_limit", "");
        engine.agent_failed(key, "rate_limit", "");
        let limits = engine.take_quota_limits();
        assert_eq!(limits.len(), 1);
        assert_eq!(limits[0].0, claude.0);
        assert_eq!(engine.chosen_account(&claude).dir.as_deref(), Some(second.as_path()));
        engine.close_task(task).unwrap();
    }

    /// The sign-in expired (Claude Code's "Login expired · Please run /login"): the next account goes on with the same
    /// session, and the task says why. With every account signed out nothing waits for usage, which wouldn't help; once
    /// the user chose an account, the agent goes on where it stopped.
    #[cfg(unix)]
    #[test]
    fn switches_account_when_the_sign_in_expired() {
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
        // The default account is signed out, the second one works.
        let script = format!(
            "echo \"args:$* home:${{CLAUDE_CONFIG_DIR:-none}}\"; \
             if [ \"$CLAUDE_CONFIG_DIR\" != {second:?} ]; then \
               printf '%s' '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"zz-1\"}}' | sh {hook} 1; \
               printf '%s' '{{\"hook_event_name\":\"StopFailure\",\"error\":\"authentication_failed\"}}' | sh {hook} 2; \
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

        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, &format!("home:{}", second.display()));
        assert!(screen(&engine, key).contains("--resume zz-1"), "{}", screen(&engine, key));
        wait_screen(&mut engine, key, "I switched you to another account");
        assert_eq!(engine.chosen_account(&claude).dir.as_deref(), Some(second.as_path()));
        assert!(engine.take_quota_limits().is_empty(), "no usage ran out");
        let switched = engine.digest(task).switched.clone().unwrap();
        assert!(switched.signed_out && switched.resumed, "{switched:?}");

        // The second one too: no account is left, the agent's own words say what to do.
        let last = engine.events_since(task, 0).unwrap().last().map_or(0, |e| e.seq);
        assert!(!engine.agent_failed(key, "authentication_failed", ""));
        assert!(engine.quota_wait(task).is_none());
        assert!(engine.events_since(task, last).unwrap().is_empty());
        // Signed in again and chosen: the running agent follows only when asked to, and goes on with its work.
        engine.choose_account(&claude, "").unwrap();
        assert_eq!(engine.started_account(key), Some(second.display().to_string()));
        follow(&mut engine, task, "").unwrap();
        assert_eq!(engine.started_account(key), Some(String::new()));
        wait_screen(&mut engine, key, "I switched you to another account");
        engine.close_task(task).unwrap();
    }

    /// `engine`'s agent for the tests of going on elsewhere: says what it was started with, and quits when it is to take up
    /// a conversation, as it has none. `start`: how it takes them up. With a second account, whose id is returned.
    #[cfg(unix)]
    fn without_conversations(start: &str) -> (tempfile::TempDir, Engine, ProjectId, String) {
        let script = "echo \"args:$*\"; case \"$*\" in *again*) exit 3 ;; esac; cat";
        let (dir, engine, project) = engine_with(script, &format!("session_id_args = []\n{start}\n"));
        let second = dir.path().join("home/accounts/claude/000000000000001");
        std::fs::create_dir_all(&second).unwrap();
        (dir, engine, project, second.display().to_string())
    }

    /// Until `key` quit: it isn't started over with its request.
    #[cfg(unix)]
    fn quits_for_good(engine: &mut Engine, key: AgentKey) {
        let session = engine.session_id(key);
        let deadline = Instant::now() + Duration::from_secs(10);
        while engine.early_exit(key).is_none() {
            assert!(Instant::now() < deadline, "still running");
            assert!(engine.retry_failed_resumes().is_empty(), "started over with the request");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(engine.retry_failed_resumes().is_empty(), "started over with the request");
        assert_eq!(engine.session_id(key), session);
        assert!(engine.keep_session.is_empty());
    }

    /// An agent is brought over to another account only when it goes on with its own conversation there: never with its
    /// request once more, or with another task's.
    #[cfg(unix)]
    #[test]
    fn an_agent_is_brought_over_only_with_its_own_conversation() {
        use duolo_core::UserError;
        let claude = duolo_core::AgentKind("claude".into());
        let on_base = crate::TaskOptions { base: Some("main".into()), on_base: true, ..Default::default() };
        let (latest, by_id) = ("resume_args = [\"again\"]", "resume_session_args = [\"again\", \"{session}\"]");
        let all = format!("{latest}\n{by_id}");
        // How it takes conversations up, its request, whether its session is known and its start was saved, whether
        // another task works in its folder; and whether it may go.
        for (start, request, known, saved, shared, goes) in [
            ("resume_args = []", "Export orders", true, true, false, false),
            (latest, "Export orders", false, true, false, true),
            (latest, "Export orders", false, true, true, false),
            (latest, "Export orders", true, true, true, false),
            (latest, "", false, true, true, false),
            (latest, "", false, true, false, true),
            (&all, "Export orders", true, true, true, true),
            (&all, "Export orders", true, false, false, false),
        ] {
            let case = format!("{start} {request:?} known {known} saved {saved} shared {shared}");
            let (_dir, mut engine, project, second) = without_conversations(start);
            let task = engine.create_task_with(&project, request, &on_base).unwrap();
            let key = engine.writer_key(task).unwrap();
            engine.start_agent(key).unwrap();
            wait_screen(&mut engine, key, "args:");
            if known {
                engine.set_session(key, "zz-1".into());
            }
            if !saved {
                let unsaved = |state: &mut State| {
                    state.task_mut(task).unwrap().agent_mut(key.agent).unwrap().launched = false;
                    Ok(())
                };
                engine.update(unsaved).unwrap();
            }
            if shared {
                engine.create_task_with(&project, "Fix login", &on_base).unwrap();
                assert!(shares_folder(engine.state(), key));
            }
            engine.choose_account(&claude, &second).unwrap();
            let session = engine.session_id(key);
            match follow(&mut engine, task, &second) {
                Ok(()) => {
                    assert!(goes, "{case}");
                    // The account turns out not to have it: it stops there.
                    quits_for_good(&mut engine, key);
                }
                Err(err) => {
                    assert!(!goes, "{case}: {err:#}");
                    assert!(matches!(err.downcast_ref(), Some(UserError::WouldStartOver { .. })), "{case}: {err:#}");
                    assert_eq!(engine.session_id(key), session, "left as it is");
                }
            }
            engine.shutdown();
        }
    }

    /// Nor when the agent isn't the one the user saw any more, or something was typed in its terminal since.
    #[cfg(unix)]
    #[test]
    fn an_agent_is_brought_over_only_as_the_user_saw_it() {
        let (_dir, mut engine, project, second) = without_conversations("resume_args = [\"again\"]");
        let claude = duolo_core::AgentKind("claude".into());
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "args:");
        engine.choose_account(&claude, &second).unwrap();
        let accounts = engine.accounts_of(&claude).unwrap();
        let session = engine.session_id(key);
        engine.write(key, b"draft").unwrap();
        // Also the one before it, of the same kind.
        let before = AgentKey { agent: key.agent + 1, ..key };
        for (seen, drop_draft, code) in [(before, true, "taskChanged"), (key, false, "unsentDraft")] {
            let err = engine.follow_chosen_account(seen, &second, &accounts, drop_draft).unwrap_err();
            assert_eq!(err.downcast_ref::<duolo_core::UserError>().unwrap().code(), code);
            assert_eq!(engine.session_id(key), session, "left as it is");
        }
        engine.follow_chosen_account(key, &second, &accounts, true).unwrap();
        assert_ne!(engine.session_id(key), session);
        engine.shutdown();
    }

    /// An error of [`Engine::set_task_account`], which left everything as it was.
    #[cfg(unix)]
    fn refused(
        engine: &mut Engine,
        key: AgentKey,
        id: Option<&str>,
        restart: bool,
        seen: Option<&crate::AccountSeen>,
    ) -> String {
        let as_it_is = |engine: &Engine| {
            (
                engine.session_id(key),
                engine.input_held_id(key),
                engine.chosen_task_account(key.task),
                engine.quota_wait(key.task).cloned(),
            )
        };
        let before = as_it_is(engine);
        let err = engine.set_task_account(key.task, id, restart, seen).unwrap_err();
        assert_eq!(as_it_is(engine), before, "left as it is");
        err.downcast_ref::<duolo_core::UserError>().unwrap().code().to_string()
    }

    /// Choosing an account for its task doesn't start a running agent over, nor lose what was typed in its terminal
    /// unless the user agreed to that. The same while it waits for usage, when it would go on at the next check.
    #[cfg(unix)]
    #[test]
    fn a_tasks_own_account_loses_nothing_unsaid() {
        for waits in [false, true] {
            for start in ["resume_args = []", "resume_args = [\"again\"]"] {
                let (_dir, mut engine, project, second) = without_conversations(start);
                let task = engine.create_task(&project, "Export orders").unwrap();
                let key = engine.writer_key(task).unwrap();
                engine.start_agent(key).unwrap();
                wait_screen(&mut engine, key, "args:");
                let drafts = start != "resume_args = []";
                if drafts {
                    engine.write(key, b"draft").unwrap();
                }
                if waits {
                    let claude = duolo_core::AgentKind("claude".into());
                    engine.wait_for_quota(key, &claude, "", crate::Cause::RanOut, Default::default());
                }
                let code = if drafts { "unsentDraft" } else { "wouldStartOver" };
                assert_eq!(refused(&mut engine, key, Some(&second), true, None), code);
                if waits {
                    assert_eq!(refused(&mut engine, key, Some(&second), false, None), code);
                }
                if drafts {
                    let session = engine.session_id(key);
                    let (to, held) = (second.clone(), engine.input_held_id(key));
                    let seen = crate::AccountSeen { agent: key.agent, account: None, to, held };
                    engine.set_task_account(task, Some(&second), true, Some(&seen)).unwrap();
                    assert_ne!(engine.session_id(key), session);
                }
                engine.shutdown();
            }
        }
    }

    /// The user agreed to what they were shown: another draft, writer, default account or account of the task's own by
    /// then isn't what they agreed to.
    #[cfg(unix)]
    #[test]
    fn a_switch_is_only_the_one_the_user_agreed_to() {
        let (_dir, mut engine, project, second) = without_conversations("resume_args = [\"again\"]");
        let claude = duolo_core::AgentKind("claude".into());
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "args:");
        engine.choose_account(&claude, &second).unwrap();
        engine.write(key, b"draft").unwrap();
        let held = engine.input_held_id(key);
        let seen = crate::AccountSeen { agent: key.agent, account: None, to: second.clone(), held };
        // More of the same draft is still that one; another after it was sent isn't.
        engine.write(key, b" goes on").unwrap();
        assert_eq!(engine.input_held_id(key), held);
        engine.write(key, b"\r").unwrap();
        assert_eq!(engine.input_held_id(key), None);
        engine.write(key, b"another").unwrap();
        assert_eq!(refused(&mut engine, key, None, true, Some(&seen)), "unsentDraft");
        let seen = crate::AccountSeen { held: engine.input_held_id(key), ..seen };

        let other = crate::AccountSeen { agent: key.agent + 1, ..seen.clone() };
        assert_eq!(refused(&mut engine, key, None, true, Some(&other)), "taskChanged");
        engine.choose_account(&claude, "").unwrap();
        assert_eq!(refused(&mut engine, key, None, true, Some(&seen)), "accountChanged");
        engine.choose_account(&claude, &second).unwrap();
        engine.set_task_account(task, Some(""), false, None).unwrap();
        assert_eq!(refused(&mut engine, key, None, true, Some(&seen)), "accountChanged");
        engine.set_task_account(task, None, false, None).unwrap();

        let session = engine.session_id(key);
        engine.set_task_account(task, None, true, Some(&seen)).unwrap();
        assert_ne!(engine.session_id(key), session);
        engine.shutdown();
    }

    /// Switching by itself as the sign-in expired doesn't start over either: an agent that can't take its conversation
    /// along stays, with its own error, and one whose conversation the next account doesn't have stops there.
    #[cfg(unix)]
    #[test]
    fn an_expired_sign_in_never_gives_the_request_again() {
        let claude = duolo_core::AgentKind("claude".into());
        let latest = "resume_args = [\"again\"]";
        // The other account can be used now, or once its usage is back: only what can go on then waits for that.
        for (start, goes, later) in [
            ("resume_args = []", false, false),
            (latest, true, false),
            ("resume_args = []", false, true),
            (latest, true, true),
        ] {
            let (_dir, mut engine, project, second) = without_conversations(start);
            engine.set_auto_switch_account(true).unwrap();
            if later {
                assert!(engine.ran_out(&claude, &second, None).is_some());
            }
            let task = engine.create_task(&project, "Export orders").unwrap();
            let key = engine.writer_key(task).unwrap();
            engine.start_agent(key).unwrap();
            wait_screen(&mut engine, key, "args:");
            engine.set_session(key, "zz-1".into());
            let session = engine.session_id(key);
            assert_eq!(engine.agent_failed(key, "authentication_failed", ""), goes);
            assert_eq!(engine.quota_wait(task).is_some(), goes && later);
            if goes && later {
                assert_eq!(engine.session_id(key), session, "it waits");
            } else if goes {
                // Not `started_account`: it may have quit already.
                assert_eq!(engine.accounts.used.get(&key).map(|a| a.id()), Some(second));
                quits_for_good(&mut engine, key);
            } else {
                assert_eq!(engine.session_id(key), session, "left as it is");
                assert_eq!(engine.accounts.limits.stopped(key), Some(crate::Cause::SignedOut));
            }
            engine.shutdown();
        }
    }

    /// Bringing an agent over stops the commands it left running in the background, which it waits to be woken by: it is
    /// told so.
    #[cfg(unix)]
    #[test]
    fn an_agent_brought_over_hears_that_its_background_commands_stopped() {
        let script = "case \"$CLAUDE_CONFIG_DIR\" in */000000000000001) state=idle ;; *) state=working ;; esac; \
                      printf \"\\033]7501;state=$state\\007\"; cat";
        let (dir, mut engine, project) = engine(script);
        let second = dir.path().join("home/accounts/claude/000000000000001");
        std::fs::create_dir_all(&second).unwrap();
        let second = second.display().to_string();
        let task = engine.create_task(&project, "Watch CI").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while engine.sessions[&key].working_reports() == 0 {
            assert!(Instant::now() < deadline, "never reported working");
            thread::sleep(Duration::from_millis(20));
        }
        engine.sessions[&key].set_turn_over(true);
        assert_eq!(engine.agent_status(key), AgentStatus::Idle);
        engine.choose_account(&duolo_core::AgentKind("claude".into()), &second).unwrap();
        follow(&mut engine, task, &second).unwrap();
        wait_screen(&mut engine, key, "stopped the commands you had running");
        assert!(!screen(&engine, key).contains("continue where you left off"));
        engine.close_task(task).unwrap();
    }

    /// An agent that finished its turn moves to the account chosen meanwhile without being told to go on: there is
    /// nothing to go on with. A task with its own account stays with it.
    #[cfg(unix)]
    #[test]
    fn a_finished_agent_follows_the_chosen_account_quietly() {
        let script = "echo \"home:${CLAUDE_CONFIG_DIR:-none}\"; printf '\\033]7501;state=idle\\007'; cat";
        let (dir, mut engine, project) = engine(script);
        let second = dir.path().join("home/accounts/claude/000000000000001");
        std::fs::create_dir_all(&second).unwrap();
        let second_id = second.display().to_string();
        let claude = duolo_core::AgentKind("claude".into());
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        let settle = |engine: &mut Engine| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while engine.agent_status(key) != AgentStatus::Idle {
                assert!(Instant::now() < deadline, "never idle");
                engine.poll_events();
                thread::sleep(Duration::from_millis(20));
            }
        };
        engine.start_agent(key).unwrap();
        settle(&mut engine);
        engine.set_task_account(task, Some(""), false, None).unwrap();
        engine.choose_account(&claude, &second_id).unwrap();
        follow(&mut engine, task, &second_id).unwrap();
        assert_eq!(engine.started_account(key), Some(String::new()), "its own account");

        engine.set_task_account(task, None, false, None).unwrap();
        // Another account was chosen since the user was asked.
        let changed = follow(&mut engine, task, "/accounts/other").unwrap_err();
        assert!(matches!(changed.downcast_ref(), Some(duolo_core::UserError::AccountChanged)), "{changed:#}");
        assert_eq!(engine.started_account(key), Some(String::new()));
        follow(&mut engine, task, &second_id).unwrap();
        wait_screen(&mut engine, key, &format!("home:{second_id}"));
        settle(&mut engine);
        for _ in 0..10 {
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        assert!(!screen(&engine, key).contains("I switched you"), "{}", screen(&engine, key));
        // Asked again, it already uses that account.
        let session = engine.session_id(key);
        follow(&mut engine, task, &second_id).unwrap();
        assert_eq!(engine.session_id(key), session);
        // The same with an account of the task's own, and going back to the one chosen: as quietly, and only when it
        // uses another.
        engine.set_task_account(task, Some(&second_id), true, None).unwrap();
        assert_eq!(engine.session_id(key), session);
        engine.choose_account(&claude, "").unwrap();
        for (own, uses) in [(None, ""), (Some(second_id.as_str()), second_id.as_str())] {
            engine.set_task_account(task, own, true, None).unwrap();
            assert_eq!(engine.started_account(key).as_deref(), Some(uses));
            settle(&mut engine);
            for _ in 0..10 {
                engine.poll_events();
                thread::sleep(Duration::from_millis(50));
            }
            assert!(!screen(&engine, key).contains("I switched you"), "{}", screen(&engine, key));
        }
        engine.set_task_account(task, None, false, None).unwrap();
        engine.choose_account(&claude, &second_id).unwrap();

        // Stopped by an expired sign-in it has work left, until the user takes over (signs in in its terminal).
        engine.set_auto_switch_account(false).unwrap();
        assert!(!engine.agent_failed(key, "authentication_failed", ""));
        assert_eq!(engine.accounts.limits.stopped(key), Some(crate::Cause::SignedOut));
        assert!(!engine.accounts.limits.busy(key), "nothing goes on by itself");
        engine.user_typed(key, b"/login\r");
        assert_eq!(engine.accounts.limits.stopped(key), None);
        engine.close_task(task).unwrap();
    }

    /// Which accounts go on after an expired sign-in: not one left out of switching, not one signed out as well; with only
    /// spent ones left it waits for those, and one that is signed out isn't waited for.
    #[cfg(unix)]
    #[test]
    fn an_expired_sign_in_goes_on_only_with_accounts_that_can() {
        use crate::Next::{Back, Choose};
        let (dir, mut engine, project) = engine("cat");
        let claude = duolo_core::AgentKind("claude".into());
        let ids: Vec<String> = (1..4)
            .map(|n| dir.path().join(format!("home/accounts/claude/00000000000000{n}")).display().to_string())
            .collect();
        ids.iter().for_each(|id| std::fs::create_dir_all(id).unwrap());
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let accounts = engine.accounts_of(&claude).unwrap();
        engine.pause_account(&claude, &ids[0], true, &accounts).unwrap();
        // The default one is signed out, the next is left out of switching: the one after that.
        assert!(engine.agent_failed(key, "authentication_failed", ""));
        assert_eq!(engine.started_account(key).as_ref(), Some(&ids[1]));
        // Out of usage: past the default one, as it is still signed out.
        assert!(engine.agent_failed(key, "rate_limit", ""));
        assert_eq!(engine.started_account(key).as_ref(), Some(&ids[2]));
        // Signed out too: waits for the spent one only.
        assert!(engine.agent_failed(key, "authentication_failed", ""));
        let wait = engine.quota_wait(task).unwrap();
        assert_eq!((wait.cause, &wait.used), (crate::Cause::SignedOut, &ids[2]));
        let names = |next| match next {
            Back(accounts) => accounts.iter().map(duolo_agent::Account::id).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        assert_eq!(names(engine.may_go_on(key)), [ids[1].clone()]);
        // Left out as well, none is left to wait for: the user chooses, or signs one in.
        let check = engine.wait_checks().remove(0);
        engine.pause_account(&claude, &ids[1], true, &accounts).unwrap();
        assert_eq!(engine.may_go_on(key), Choose);
        engine.signed_in(&claude, "");
        assert_eq!(names(engine.may_go_on(key)), [String::new()]);
        assert!(!engine.quota_checked(&check, &[], crate::WaitStep::Choose), "read before all that");
        // It goes on, and says why it left the account.
        let check = engine.wait_checks().remove(0);
        assert!(engine.quota_checked(&check, &[], crate::WaitStep::GoOn(accounts[0].clone())));
        assert_eq!(engine.started_account(key), Some(String::new()));
        assert!(engine.digest(task).switched.unwrap().signed_out);

        // A task that keeps to its account doesn't move, and neither does any with switching off: no wait, nothing said.
        engine.set_task_account(task, Some(""), false, None).unwrap();
        let last = engine.events_since(task, 0).unwrap().last().map_or(0, |e| e.seq);
        assert!(!engine.agent_failed(key, "authentication_failed", ""));
        engine.set_task_account(task, None, false, None).unwrap();
        engine.pause_account(&claude, &ids[0], false, &accounts).unwrap();
        engine.set_auto_switch_account(false).unwrap();
        let chosen = engine.chosen_account_id(&claude);
        assert!(!engine.agent_failed(key, "authentication_failed", ""));
        assert_eq!((engine.started_account(key), engine.chosen_account_id(&claude)), (Some(String::new()), chosen));
        assert!(engine.quota_wait(task).is_none() && engine.events_since(task, last).unwrap().is_empty());

        // Signed in again in its own terminal, which Duolo isn't told: running out of usage later, it waits for that.
        assert!(engine.agent_failed(key, "rate_limit", ""));
        assert!(!engine.quota_wait(task).unwrap().needs_choice);
        assert_eq!(names(engine.may_go_on(key)), [String::new()]);
        engine.accounts.limits.end(key);
        // So does work done with it; that one says nothing about an account that ran out.
        let out = |engine: &Engine| engine.wait_checks().remove(0).next();
        assert!(!engine.agent_failed(key, "authentication_failed", ""));
        engine.wait_for_quota(key, &claude, "", crate::Cause::SignedOut, Default::default());
        assert_eq!(out(&engine), Choose);
        // As Claude Code says that a turn got through, with nothing left running in the background.
        let hooks = engine.hook_dir(key);
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("1.json"), r#"{"hook_event_name": "Stop", "background_tasks": []}"#).unwrap();
        engine.poll_events();
        assert_eq!(names(out(&engine)), [String::new()]);
        engine.accounts.limits.end(key);

        // Another account is the one new tasks use, and one of the tasks left on this one says that it expired: the
        // other, waiting for its usage, isn't moved while switching is off.
        engine.choose_account(&claude, &ids[2]).unwrap();
        engine.wait_for_quota(key, &claude, "", crate::Cause::RanOut, Default::default());
        assert_eq!(names(out(&engine)), [String::new()]);
        let other = engine.create_task(&project, "Fix login").unwrap();
        let other = engine.writer_key(other).unwrap();
        engine.start_agent(other).unwrap();
        engine.use_account(other, duolo_agent::Account::default_account());
        assert!(!engine.agent_failed(other, "authentication_failed", ""));
        assert_eq!(out(&engine), Choose);
        engine.signed_in(&claude, "");
        engine.accounts.limits.end(key);
        engine.close_task(other.task).unwrap();

        // A refused key of the user's own isn't the account's: every account would run on it.
        engine.set_auto_switch_account(true).unwrap();
        let settings = |engine: &Engine| match engine.home_of(key) {
            duolo_agent::Home::At(root) => root.join("settings.json"),
            other => panic!("{other:?}"),
        };
        let settings = settings(&engine);
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, r#"{"env": {"ANTHROPIC_API_KEY": "revoked"}}"#).unwrap();
        // Nor does one that works say that the account is signed in.
        engine.accounts.limits.mark_signed_out(&claude, "");
        engine.sign_in_works(key);
        assert!(engine.accounts.limits.signed_out(&claude).contains(""));
        let last = engine.events_since(task, 0).unwrap().last().map_or(0, |e| e.seq);
        assert!(!engine.agent_failed(key, "authentication_failed", ""));
        assert!(engine.reviews_on_own_key(task, &claude, ""));
        assert_eq!(engine.started_account(key), Some(String::new()));
        assert!(engine.events_since(task, last).unwrap().is_empty());
        std::fs::remove_file(&settings).unwrap();
        assert!(!engine.reviews_on_own_key(task, &claude, ""));
        engine.sign_in_works(key);
        assert!(!engine.accounts.limits.signed_out(&claude).contains(""));
        engine.set_auto_switch_account(false).unwrap();

        // What waits since its sign-in expired goes on once that account is signed in, not another one.
        engine.wait_for_quota(key, &claude, "", crate::Cause::SignedOut, Default::default());
        engine.signed_in(&claude, &ids[0]);
        assert!(engine.quota_wait(task).unwrap().chose.is_none());
        engine.signed_in(&claude, "");
        assert_eq!(engine.may_go_on(key), crate::Next::Now(accounts[0].clone()));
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
        let mut checks = engine.wait_checks();
        assert_eq!((checks.len(), checks[0].wait.tries), (1, 0));
        // Reported again meanwhile: still the one wait.
        engine.agent_failed(key, "rate_limit", "");
        assert_eq!(engine.wait_checks().len(), 1);

        // What was read for an earlier wait (it went on and ran out again meanwhile) changes nothing.
        let mut earlier = checks.remove(0);
        earlier.wait.seq = seq - 1;
        engine.quota_checked(&earlier, &[], crate::WaitStep::Wait { until: Some(1) });
        engine.quota_checked(&earlier, &[], crate::WaitStep::GoOn(duolo_agent::Account::default_account()));
        assert_eq!(engine.quota_wait(task).map(|w| (w.seq, w.until)), Some((seq, None)));
        // The host read when it's back; then usage is back.
        let read = engine.wait_check(key).unwrap();
        engine.quota_checked(&read, &[], crate::WaitStep::Wait { until: Some(4_000_000_000) });
        assert_eq!(engine.quota_wait(task).map(|w| (w.seq, w.until)), Some((seq, Some(4_000_000_000))));
        engine.usage_back(key);
        assert!(engine.quota_wait(task).is_none());
        let events = wait_for(&mut engine, "going on and waiting again", |events| {
            events.iter().any(|e| matches!(e.kind, EventKind::AccountSwitched { .. }))
                && events.iter().any(|e| matches!(e.kind, EventKind::NoAccountLeft { .. }))
        });
        assert!(events.iter().any(|e| matches!(&e.kind, EventKind::AccountSwitched { from, to, resumed: true, .. } if from.is_empty() && to.is_empty())));
        assert_eq!(engine.quota_wait(task).unwrap().tries, 1, "ran out again right away");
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
        engine.wake_quota_wait(key, "");
        engine.limit_reset(&duolo_core::AgentKind("claude".into()), "");
        assert!(engine.quota_wait(task).is_some_and(|w| w.chose.is_some()));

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
        assert!(
            matches!(engine.may_go_on(key), crate::Next::Back(only) if only.len() == 1 && only[0].id() == second_id)
        );
        assert_eq!(engine.chosen_account(&claude).id(), "", "the other accounts are left alone");
        // Choosing an account for the kind doesn't wake a task with its own.
        engine.choose_account(&claude, "").unwrap();
        assert!(engine.quota_wait(task).unwrap().chose.is_none());
        // Another account for the task meanwhile wins over what the wait read: it goes on with the new choice.
        engine.set_task_account(task, Some(""), false, None).unwrap();
        assert_eq!(engine.quota_wait(task).unwrap().chose.as_deref(), Some(""), "its next start is now");
        engine.set_task_account(task, Some(&second_id), false, None).unwrap();

        // Back to the one chosen for the kind, now.
        engine.set_task_account(task, None, true, None).unwrap();
        assert_eq!(engine.chosen_task_account(task), None);
        assert!(engine.quota_wait(task).is_none());
        wait_screen(&mut engine, key, "continue where you left off");
        assert!(!screen(&engine, key).contains(&second_id), "{}", screen(&engine, key));
        let events = engine.events_since(task, 0).unwrap();
        assert!(events.iter().any(|e| matches!(&e.kind, EventKind::AccountSwitched { to, .. } if to.is_empty())));

        // Switched by the user with usage left: told so, and nothing in the task says an account ran out.
        let last = events.last().map_or(0, |e| e.seq);
        engine.set_task_account(task, Some(&second_id), true, None).unwrap();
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
        engine.stay();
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

    /// Installed with a Node nvm doesn't use now: a task starts it with that Node, as the environment check does.
    #[cfg(unix)]
    #[test]
    fn an_agent_of_another_node_starts_with_that_node() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, engine, _) = engine("cat");
        drop(engine);
        let bin = dir.path().join("v20/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let node = "#!/bin/sh\necho \"its own node\"; cat";
        for (name, text) in [("duolo-test-agent20", "#!/usr/bin/env duolo-test-node20\n"), ("duolo-test-node20", node)]
        {
            std::fs::write(bin.join(name), text).unwrap();
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        duolo_core::process::add_lookup_dirs([bin.clone()]);
        let home = dir.path().join("home");
        std::fs::write(home.join("config.toml"), "[agents.claude]\ncommand = \"duolo-test-agent20\"\n").unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        engine.set_cli_dir(dir.path().join("bin"));
        // Chat gets the same variable.
        let dirs = |program: &str| -> Vec<_> {
            std::env::split_paths(&engine.cli_path_var(program).unwrap().1).take(2).collect()
        };
        assert_eq!(dirs("duolo-test-agent20"), [dir.path().join("bin"), bin.clone()]);
        assert!(!dirs("sh").contains(&bin));
        let project = engine.state().projects[0].id.clone();
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "its own node");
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

    /// Resuming fails over something else than the session (no network, a broken config) while its record is there: it
    /// isn't replaced by a new one that is given the request again, and starting it again resumes it.
    #[test]
    fn a_failed_resume_keeps_a_session_that_is_still_there() {
        let script = "case \"$*\" in *--resume*) echo 'no network'; exit 1;; esac; echo \"args:$*\"; cat";
        let (dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "args:");
        let agent = |engine: &Engine| engine.state().task(task).unwrap().agents[0].clone();
        let session = agent(&engine).session.unwrap();
        let worktree = duolo_core::paths::real(&engine.state().task(task).unwrap().worktree).unwrap();
        let name: String =
            worktree.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let records = dir.path().join("user-home/.claude/projects").join(name);
        std::fs::create_dir_all(&records).unwrap();
        let record = records.join(format!("{session}.jsonl"));
        std::fs::write(&record, "{}\n").unwrap();
        engine.stop_agent(key);

        // Twice: started again by the user, it is the same session that is resumed.
        for _ in 0..2 {
            engine.start_agent(key).unwrap();
            let failed = engine.session_id(key);
            let deadline = Instant::now() + Duration::from_secs(20);
            while engine.early_exit(key).is_none() || engine.is_looking_into(key) {
                assert!(Instant::now() < deadline, "still going");
                assert!(engine.retry_failed_resumes().is_empty(), "started over with the request");
                thread::sleep(Duration::from_millis(20));
            }
            assert!(engine.retry_failed_resumes().is_empty(), "started over with the request");
            assert_eq!(engine.session_id(key), failed);
            assert_eq!(agent(&engine).session.as_ref(), Some(&session));
        }

        // Once its record is gone there is nothing to keep.
        std::fs::remove_file(&record).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while engine.retry_failed_resumes().is_empty() {
            assert!(Instant::now() < deadline, "not started over");
            thread::sleep(Duration::from_millis(20));
        }
        assert_ne!(agent(&engine).session.as_ref(), Some(&session));
        wait_screen(&mut engine, key, "Export orders");
        engine.shutdown();
    }

    /// Duolo can't look for this agent's sessions: whether it is on record as having done anything decides.
    #[test]
    fn a_failed_resume_of_an_agent_without_records_goes_by_what_it_did() {
        for worked in [false, true] {
            let (dir, engine, project) = engine("cat");
            drop(engine);
            let plugin = dir.path().join("home/agents/toy");
            std::fs::create_dir_all(&plugin).unwrap();
            let manifest = "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"sh\"\n\
                 [start]\nargs = [\"-c\", \"case \\\"$*\\\" in *again*) exit 3;; esac; exec cat\", \"toy\"]\n\
                 resume_args = [\"again\"]\nprompt = \"argument\"\n\
                 [screen]\napproval = []\nbusy = []\nchoosing = []\n";
            std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
            let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
            let toy = duolo_core::AgentKind("toy".into());
            let opts = crate::TaskOptions { writer: Some(toy), ..Default::default() };
            let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
            let key = engine.writer_key(task).unwrap();
            engine.start_agent(key).unwrap();
            if worked {
                let tool = EventKind::Tool { agent: key.agent, tool: "Edit".into(), target: "a.rs".into(), call: None };
                engine.record(task, tool);
            }
            engine.stop_agent(key);
            engine.start_agent(key).unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut again = Vec::new();
            while again.is_empty() && (engine.early_exit(key).is_none() || engine.is_looking_into(key)) {
                assert!(Instant::now() < deadline, "still going");
                again = engine.retry_failed_resumes();
                thread::sleep(Duration::from_millis(20));
            }
            again.extend(engine.retry_failed_resumes());
            assert_eq!(again.is_empty(), worked);
            engine.shutdown();
        }
    }

    /// Looking for the agent's records goes through folders, which everything else would wait for.
    #[test]
    fn a_failed_resume_is_looked_into_without_the_lock() {
        let (_dir, mut engine, project) = engine("case \"$*\" in *--resume*) exit 1;; esac; cat");
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        engine.stop_agent(key);
        engine.start_agent(key).unwrap();
        let engine = std::sync::Mutex::new(engine);
        let before = crate::held::slow_calls();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !crate::held::lock(&engine).is_looking_into(key) {
            assert!(Instant::now() < deadline, "not looked into");
            assert!(crate::held::lock(&engine).retry_failed_resumes().is_empty(), "decided under the lock");
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(crate::held::slow_calls(), before);
        engine.into_inner().unwrap().shutdown();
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

    /// The model and level shown for a terminal are its last reply's, also when changed there; a new start has said
    /// nothing yet.
    #[test]
    fn a_terminal_tells_the_model_it_works_with() {
        let (dir, mut engine, project) = engine_with("cat", "session_id_args = []\n");
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        assert_eq!(engine.model_in_use(key), None);
        let worktree = engine.state().task(task).unwrap().worktree.display().to_string();
        let folder: String =
            worktree.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
        let sessions = dir.path().join("user-home/.claude/projects").join(folder);
        std::fs::create_dir_all(&sessions).unwrap();
        let mut record = String::new();
        for (model, effort) in [("claude-opus-5-5", "medium"), ("claude-opus-5-6", "high")] {
            record += &format!(
                "{{\"type\":\"assistant\",\"timestamp\":\"2100-01-01T00:00:00Z\",\"effort\":\"{effort}\",\
                 \"message\":{{\"model\":\"{model}\",\"content\":[]}}}}\n"
            );
            std::fs::write(sessions.join("aaaa-1.jsonl"), &record).unwrap();
            let want = Some((model.to_string(), Some(effort.to_string())));
            let deadline = Instant::now() + Duration::from_secs(15);
            while engine.model_in_use(key) != want {
                assert!(Instant::now() < deadline, "{:?}", engine.model_in_use(key));
                engine.poll_events();
                thread::sleep(Duration::from_millis(50));
            }
        }
        assert_eq!(engine.chosen_model(key), None, "only told, not chosen for the task");
        engine.stop_agent(key);
        assert_eq!(engine.model_in_use(key), None);
        engine.start_agent(key).unwrap();
        assert_eq!(engine.model_in_use(key), None);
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
