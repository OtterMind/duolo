//! 任务的事件流和远程命令：电脑端界面、以后的手机端和云端同步都用这套格式。
//!
//! 事件按任务编号，从 1 开始递增（`seq`），客户端断线重连时只需要说"我有到第几条"，补发之后的即可。
//! 事件里只放数据（文件路径、命令、状态码），不放给人看的句子：客户端按自己的语言显示。

use serde::{Deserialize, Serialize};

use crate::model::TaskId;

/// 任务里发生的一件事。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskEvent {
    pub task: TaskId,
    /// 任务内从 1 开始递增。
    pub seq: u64,
    /// Unix 毫秒。
    pub at: u64,
    #[serde(flatten)]
    pub kind: EventKind,
}

/// 说话的一方。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speaker {
    User,
    Agent,
}

/// An image sent with a message. The computer keeps it as a file under `attachments/` ([`crate::Paths::image`]),
/// named by `id`; a phone seals a copy onto the relay server first (see docs/design/attachments.md).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Image {
    /// Random base64url ([`Image::valid_id`]): the file's name on the computer, and the sealed copy's on the server.
    pub id: String,
    /// One of [`Image::TYPES`].
    pub mime: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// Size and SHA-256 (hex) of the image itself, checked once the sealed copy is opened.
    #[serde(default)]
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
    /// From a phone: the key (base64, 32 bytes) that opens the copy it sealed onto the server. Only ever inside an
    /// end-to-end encrypted command; none once the image is on the computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

impl Image {
    /// The images agents take, and their files' extensions.
    pub const TYPES: &'static [(&'static str, &'static str)] =
        &[("image/jpeg", "jpg"), ("image/png", "png"), ("image/webp", "webp"), ("image/gif", "gif")];
    /// Most images in one message.
    pub const MAX: usize = 9;

    /// Ids are 16 to 64 base64url characters, so one never names a file outside `attachments/`.
    pub fn valid_id(id: &str) -> bool {
        (16..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }

    /// The file's name, or None when the id or type isn't one Duolo takes.
    pub fn file_name(&self) -> Option<String> {
        let ext = Self::TYPES.iter().find(|(mime, _)| *mime == self.mime)?.1;
        Self::valid_id(&self.id).then(|| format!("{}.{ext}", self.id))
    }

    /// The type of an image file by its extension (the reverse of [`Image::file_name`]).
    pub fn mime_of(path: &std::path::Path) -> Option<&'static str> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Self::TYPES.iter().find(|(_, e)| *e == ext).map(|(mime, _)| *mime)
    }

    /// The type of an image by its first bytes, None when it's none of [`Image::TYPES`].
    pub fn sniff(data: &[u8]) -> Option<&'static str> {
        Some(match data {
            [0xFF, 0xD8, 0xFF, ..] => "image/jpeg",
            [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] => "image/png",
            [b'G', b'I', b'F', b'8', ..] => "image/gif",
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
            _ => return None,
        })
    }
}

/// The effective prompt and the plugins that changed it, in execution order.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PromptTransform {
    pub sent: String,
    pub plugins: Vec<String>,
}

/// A tool call in chat mode, beside what every client shows. What it was given and gave back is on the computer, by
/// `id` (the desktop's `tool_detail`).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    /// Lines it changed in files.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub insertions: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub deletions: u32,
    /// Each file it changed, when there are several: the event's target names only the first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<ChangedFile>,
}

/// A file one tool call changed, relative to the task's folder.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub insertions: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub deletions: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Leaves out what a chat took back ([`EventKind::Rewound`]). `events` are a task's, in order.
pub fn without_rewound(events: Vec<TaskEvent>) -> Vec<TaskEvent> {
    let mut kept: Vec<TaskEvent> = Vec::with_capacity(events.len());
    for event in events {
        if let EventKind::Rewound { to, .. } = event.kind {
            // What happened to the task itself meanwhile stays.
            kept.retain(|e| {
                let said = matches!(
                    e.kind,
                    EventKind::Message { .. }
                        | EventKind::Tool { .. }
                        | EventKind::Thought { .. }
                        | EventKind::Compacted { .. }
                        | EventKind::Prompt { .. }
                        | EventKind::AgentError { .. }
                );
                e.seq < to || !said
            });
        }
        kept.push(event);
    }
    kept
}

/// One question of a form an agent asks in chat mode (Claude's AskUserQuestion, Codex's request_user_input):
/// answered all at once, with [`Command::AnswerForm`].
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    /// A short name for it (a tab's title), may be empty.
    #[serde(default)]
    pub header: String,
    pub question: String,
    /// May be empty: then only the user's own words answer it.
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    /// Any number of options may be picked; otherwise one.
    #[serde(default)]
    pub multi: bool,
    /// The user may answer in their own words.
    #[serde(default)]
    pub other: bool,
    /// What the user writes is a secret (a password, a key): not shown as it is typed.
    #[serde(default)]
    pub secret: bool,
    /// A standalone text dialog accepts empty input and preserves whitespace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_input: Option<TextInput>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TextInput {
    #[serde(default)]
    pub multiline: bool,
    #[serde(default)]
    pub prefill: String,
    #[serde(default)]
    pub placeholder: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

/// The answer to one [`Question`]: the options picked (from 0) and the user's own words, either may be empty.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormAnswer {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub picked: Vec<usize>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

impl FormAnswer {
    /// It fits `question`: the options exist, at most one unless it is multi-select, words only where they may be
    /// given, and something is answered.
    pub fn fits(&self, question: &Question) -> bool {
        let mut picked = self.picked.clone();
        picked.sort_unstable();
        picked.dedup();
        let options_fit = picked.len() == self.picked.len()
            && self.picked.iter().all(|&i| i < question.options.len())
            && (question.multi || self.picked.len() <= 1);
        let words = !self.text.trim().is_empty();
        let words_fit = !words || question.other || question.options.is_empty();
        options_fit && words_fit && (words || !self.picked.is_empty() || question.text_input.is_some())
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventKind {
    /// 任务建好了。
    TaskCreated {
        title: String,
        branch: String,
    },
    /// 任务有了标题或换了分支名。
    TaskRenamed {
        title: String,
        branch: String,
    },
    TaskClosed,
    /// 一条对话：你说的话，或者 Agent 的回复。
    Message {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transform: Option<PromptTransform>,
        speaker: Speaker,
        agent: u32,
        text: String,
        /// Images the user sent with it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Image>,
    },
    /// The agent used a tool: `tool` is its name (Read, Edit, Bash…), `target` a file's path or a command.
    Tool {
        agent: u32,
        tool: String,
        target: String,
        /// In chat mode: what else is known of the call.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call: Option<ToolCall>,
    },
    /// What the agent thought before going on, in chat mode, for agents that tell. Clients that don't know it leave it
    /// out.
    Thought {
        agent: u32,
        text: String,
    },
    /// The agent summed up the conversation so far to make room in its context (chat mode).
    Compacted {
        agent: u32,
    },
    /// The user took the chat back to before the message `to` (its event's number): neither the agent nor clients have
    /// anything from there up to this event any more.
    Rewound {
        agent: u32,
        to: u64,
        /// The task's files went back too: a commit of them as they were just before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        saved: Option<String>,
    },
    /// Agent 的状态变了：`not_started`、`running`、`needs_input`、`idle`、`exited`、`failed`。
    Status {
        agent: u32,
        status: String,
    },
    /// Agent 在等你选：问题、说明（例如要运行的命令）和选项（例如 允许 / 拒绝）。
    /// A form (`questions` not empty) has no `options`: it is answered with [`Command::AnswerForm`], so a client
    /// that knows no forms cannot answer it by an option.
    Prompt {
        agent: u32,
        question: String,
        detail: String,
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        questions: Vec<Question>,
    },
    /// Agent 请求授权（来自它的钩子）：用什么工具、对什么（文件路径、命令）。
    Approval {
        agent: u32,
        tool: String,
        target: String,
    },
    /// 换了写代码的 Agent：`from` 换下来，`to`（`kind` 插件）接手。
    WriterChanged {
        from: u32,
        to: u32,
        kind: String,
    },
    /// 额度用完换账号时，上下文太大（到了窗口的一定比例），没有接回原来的会话，而是开了新会话接着做：
    /// `from` 换下来（还能接回，见 [`Command::ResumeSession`]），`to` 带着交接说明接手。
    /// `tokens` 是原来会话的上下文大小，`window` 是模型的窗口。
    FreshSession {
        from: u32,
        to: u32,
        tokens: u64,
        window: u64,
    },
    /// Agent `agent`'s account ran out and it went on with account `to`; `from` == `to` when it waited for that
    /// account's usage to come back. Accounts are named by their token (`account_token` in duolo-engine, empty for
    /// the default account), never their folder or email. `fresh`: it went on in a new session
    /// ([`EventKind::FreshSession`] follows). `apart`: it did because the new account can't open the old one's
    /// conversations, which nothing else says. `resumed`: false when it couldn't be started again. `signed_out`: `from`
    /// didn't run out, its sign-in expired.
    AccountSwitched {
        agent: u32,
        from: String,
        to: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fresh: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        apart: bool,
        #[serde(default = "yes")]
        resumed: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        signed_out: bool,
    },
    /// Agent `agent`'s account ran out and no account could go on: it waits for usage to come back and then goes on by
    /// itself. `resets_at` (Unix milliseconds): the earliest any of them is back, when known. `signed_out`: its account
    /// didn't run out, its sign-in expired, so signing in again goes on too.
    NoAccountLeft {
        agent: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resets_at: Option<u64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        signed_out: bool,
    },
    /// Agent `agent` was started without the model chosen for the task (`model`): it isn't among the models the agent
    /// offers, or the agent refused it. It runs on its own default.
    ModelUnavailable {
        agent: u32,
        model: String,
    },
    /// Agent `agent` couldn't do the user's turn in chat mode, in its own words (`text`, not translated): a missing API
    /// key, a refused request. Shown where the conversation is, so a phone sees why nothing came back.
    AgentError {
        agent: u32,
        text: String,
    },
    /// 换了审阅的 Agent（插件 id）。
    ReviewerChanged {
        reviewer: String,
    },
    /// 后台审阅开始。
    ReviewStarted {
        reviewer: String,
    },
    /// 后台审阅结束：`verdict` 是 `pass`、`issues`、`rework` 或 `unknown`（[`crate::Verdict::code`]），审阅失败时 `ok` 为假。
    ReviewFinished {
        ok: bool,
        verdict: String,
        issues: u32,
        summary: String,
    },
    /// 改动统计变了。
    Diff {
        files: u32,
        insertions: u32,
        deletions: u32,
    },
    /// Duolo Bot started over in a new conversation: its agent's next session starts fresh, and what came before is an
    /// earlier conversation (clients show it on request).
    ConversationStarted,
    /// Something Duolo told Duolo Bot on its own, not the user (a dispatched task stopped, the day's summary of
    /// scheduled tasks, what a patrol found, a reminder): clients fold it, and the bot's answer to it, into one line,
    /// so the conversation stays the user's. Clients that don't know it leave it out.
    Notice {
        agent: u32,
        text: String,
    },
}

/// A review finding as the user saw it: its number and revision.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindingRevision {
    pub item: u32,
    pub revision: u64,
}

/// 从别的设备（手机）发给电脑的命令。电脑执行后回一个 [`CommandResult`]。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// 新建任务。没给的选项按电脑上的默认值。
    CreateTask {
        project: String,
        prompt: String,
        #[serde(default)]
        repo: Option<String>,
        #[serde(default)]
        base: Option<String>,
        #[serde(default)]
        branch: Option<String>,
        #[serde(default)]
        writer: Option<String>,
        #[serde(default)]
        reviewer: Option<String>,
        /// Images that go with the request ([`crate::wire::feature::IMAGES`]).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Image>,
        /// The account the writer uses (`AccountOverview::id`, the token), only that one
        /// ([`crate::wire::feature::TASK_ACCOUNT`]); absent: the one chosen for its kind of agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        /// The project's other repositories the task changes too, by name, `repo` (by name or path) the main one
        /// ([`crate::wire::feature::MULTI_REPO`]).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        repos: Vec<String>,
        /// The writer's model ([`crate::wire::feature::TASK_MODEL`]); absent: its default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The branch each of `repos` starts from, by name ([`crate::wire::feature::REPO_BASES`]); one not here starts
        /// from the project's default for it, else the one checked out in it. The main one's is `base`.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        bases: std::collections::BTreeMap<String, String>,
    },
    /// Adds a project from a phone ([`crate::wire::feature::CREATE_PROJECT`]): clones `url` into the computer's
    /// projects folder (in the background, its progress in the overview's `adding`), or makes an empty folder `name`.
    /// With [`crate::wire::feature::PROJECT_SOURCES`]: `urls` cloned one after another into the folder `name`, one
    /// project; or `path`, a folder already on the computer (as [`crate::wire::DesktopMessage::Folders`] names it).
    CreateProject {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        urls: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// 给任务的 Agent 发一句话（Agent 没在运行时先接着上次的会话启动）。
    SendMessage {
        task: TaskId,
        text: String,
        /// Images that go with it ([`crate::wire::feature::IMAGES`]); the text may then be empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Image>,
    },
    /// 回答 Agent 正在等的选择，`option` 从 0 开始。
    /// `prompt` 是被回答的那条 [`EventKind::Prompt`] 的编号：Agent 已经在等别的了就不执行，
    /// 避免晚到的"允许"批准了另一条命令。别的设备发来的必须带。
    Answer {
        task: TaskId,
        option: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<u64>,
    },
    /// Answers a form ([`EventKind::Prompt`] with `questions`): one answer for each question, in their order.
    /// `prompt` is that event's number, as with [`Command::Answer`].
    AnswerForm {
        task: TaskId,
        prompt: u64,
        answers: Vec<FormAnswer>,
    },
    /// 认不出 Agent 要用户选什么时，照着终端画面按键（见 [`crate::wire::TaskOverview::screen`]）。
    /// `keys` 只能是 [`screen_key`] 认的那几个；`screen` 是按键的人看到的画面，和现在的不一样就不按，
    /// 避免画面已经变了、晚到的按键答了别的。
    PressKeys {
        task: TaskId,
        keys: Vec<String>,
        screen: String,
    },
    /// Stops what the agent is doing (as Esc in its terminal). `keep`: messages it has not read stay, on hold; from a
    /// phone that doesn't show them ([`crate::wire::feature::WAITING_MESSAGES`]) they are dropped.
    Interrupt {
        task: TaskId,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep: bool,
    },
    /// Takes back a message the agent has not read ([`crate::wire::TaskOverview::unread`]); nothing to do when it has
    /// read it meanwhile. Needs [`crate::wire::feature::WAITING_MESSAGES`], like the next.
    WithdrawMessage {
        task: TaskId,
        message: u64,
    },
    /// Stops what the agent is doing, if anything, so that it reads this message now.
    SendMessageNow {
        task: TaskId,
        message: u64,
    },
    StartReview {
        task: TaskId,
    },
    /// 换写代码的 Agent（插件 id），新的马上启动。
    SwitchWriter {
        task: TaskId,
        agent: String,
    },
    /// 换账号时开了新会话（[`EventKind::FreshSession`]）后，改为接回原来的会话。
    ResumeSession {
        task: TaskId,
    },
    /// 换审阅的 Agent（插件 id）。
    SetReviewer {
        task: TaskId,
        agent: String,
    },
    CloseTask {
        task: TaskId,
    },
    /// 打开调度：没有 bot 时新建，结果里带 bot 的任务。
    OpenBot,
    /// Start Duolo Bot over in a new conversation (see `Engine::new_bot_conversation`).
    NewBotConversation,
    /// Approve the dispatch bot's plan: create tasks, start agents, run actions.
    ApprovePlan {
        plan: u64,
        /// Only the ticked items (from 1: tasks, automations, actions); absent means all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        items: Option<Vec<u32>>,
    },
    DiscardPlan {
        plan: u64,
    },
    /// Cancel a wake-up the bot set for itself.
    CancelWake {
        wake: u64,
    },
    /// 暂停或恢复定时任务。
    SetAutomationEnabled {
        automation: u64,
        enabled: bool,
    },
    /// 立即运行一次定时任务。
    RunAutomation {
        automation: u64,
    },
    /// 对审阅里写代码的 Agent 不改的那条：`accepted` 同意不改，`must_fix` 还是要改（交回给它）。
    DecideFindingSeen {
        task: TaskId,
        item: u32,
        decision: String,
        round: u32,
        revision: u64,
    },
    DecideFinding {
        task: TaskId,
        item: u32,
        decision: String,
    },
    /// The user looked at these findings of review round `round`, each at its `revision`, and closed the review: they
    /// leave Duolo Bot's list of what waits for you, undecided, until they change. One changed since is left as it is.
    FindingsLooked {
        task: TaskId,
        round: u32,
        items: Vec<FindingRevision>,
    },
    /// Review the task with `reviewer` (remembered as the task's and the default reviewer, like `duolo handoff
    /// --review`), or with its own reviewer when absent; a re-review when the last round had findings. `reason` goes
    /// on the verdict; `focus` is what the user asks the reviewer to look at, added to its instructions.
    ReviewWith {
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reviewer: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        focus: Option<String>,
    },
    /// Stop the review that started with event `run` ([`crate::wire::TaskOverview::review_run`]); refused
    /// (`reviewChanged`) when another one runs now.
    CancelReview {
        task: TaskId,
        run: u64,
    },
    /// Send the open P0 findings of review round `round` (or only `items`) to the writer, worded by the computer; the
    /// whole verdict when it has no findings. Refused (`reviewChanged`) when the last round isn't `round` any more.
    SendFindings {
        task: TaskId,
        round: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        items: Option<Vec<u32>>,
        /// Another agent to fix them: it takes the task over. Computers without
        /// [`crate::wire::feature::SEND_FINDINGS_TO`] ignore it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fixer: Option<String>,
    },
    /// Hand the task to agent `to`, like `duolo handoff`: see [`HandoffMode`]. `request` is the user's note: added to
    /// the handoff for `relay` and `fork`, the reviewer's focus for `review`.
    Handoff {
        task: TaskId,
        to: String,
        mode: HandoffMode,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        request: String,
        /// What the user saw when confirming a relay; the computer refuses (`taskChanged`) when it changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<HandoffSeen>,
    },
    /// Agents of kind `agent` started from now on use this account (`AccountOverview::id`, not its folder).
    ChangeAccount {
        agent: String,
        account: String,
        previous: String,
        version: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<String>,
    },
    ChooseAccount {
        agent: String,
        account: String,
    },
    /// Switch to the next account when an agent runs out of usage.
    SetAutoSwitchAccount {
        on: bool,
    },
    /// The account the task's writer uses (`AccountOverview::id`; absent: the one chosen for its kind of agent), from
    /// its next start, or now when `restart` ([`crate::wire::feature::TASK_ACCOUNT`]).
    SetTaskAccount {
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        #[serde(default)]
        restart: bool,
    },
    /// The task's agent waiting for usage to come back, or that couldn't start after switching accounts, goes on now
    /// ([`crate::wire::feature::RESTART_AGENT`]).
    RestartAgent {
        task: TaskId,
    },
    /// Runs the task's writer in its terminal or its chat mode, going on with the same conversation
    /// ([`crate::wire::feature::SET_SURFACE`]): a phone switches a chat to the terminal to mirror it.
    SetSurface {
        task: TaskId,
        surface: crate::Surface,
    },
    /// Commits what is uncommitted, pushes the task's branch and opens a pull request into the remote's default branch,
    /// with the task's title and request ([`crate::wire::feature::DELIVER`]); the result's `url` is the pull request's.
    CreatePr {
        task: TaskId,
        #[serde(default)]
        draft: bool,
    },
    /// Commits what is uncommitted and merges the task's branch into its base ([`crate::wire::feature::DELIVER`]), with a
    /// merge commit only when `merge_commit` (asked for after `mergeNotFastForward`); `push` then pushes the branch and
    /// the merge.
    MergeTask {
        task: TaskId,
        #[serde(default)]
        merge_commit: bool,
        #[serde(default)]
        push: bool,
    },
    /// Spends one of the account's usage-limit resets (`AccountOverview::id`); needs
    /// [`crate::wire::feature::RESET_LIMITS`]. Nothing to reset now and none left come back as their errors
    /// (`usageResetNothing`, `usageResetNoCredit`): no reset was spent.
    ResetUsageLimit {
        agent: String,
        account: String,
    },
}

/// How [`Command::Handoff`] hands a task over.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffMode {
    /// The agent takes over in the same worktree; the writer stops.
    Relay,
    /// A new task on a copy of the current code, for the agent; the original goes on. The result's `task` is the new one.
    Fork,
    /// The agent reviews the task (remembered as its reviewer), like [`Command::ReviewWith`].
    Review,
}

/// The writer a relay was confirmed for: its kind, when its current status began (`TaskOverview::since`) and how
/// many times it had been given work (`TaskOverview::turn`). A status is recorded a moment after it changes; the turn
/// counts a message the instant it is sent.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffSeen {
    pub writer: String,
    pub since: u64,
    #[serde(default)]
    pub turn: u64,
}

fn yes() -> bool {
    true
}

/// The keys a phone may press from the screen ([`Command::PressKeys`]) and the bytes they send: option numbers,
/// arrows, Enter, Esc, Tab and Space.
/// Only these: they cannot be used to type text or run a command.
pub fn screen_key(name: &str) -> Option<&'static str> {
    Some(match name {
        "1" => "1",
        "2" => "2",
        "3" => "3",
        "4" => "4",
        "5" => "5",
        "6" => "6",
        "7" => "7",
        "8" => "8",
        "9" => "9",
        "enter" => "\r",
        "esc" => "\u{1b}",
        "tab" => "\t",
        // Ticks a box in a multi-select form.
        "space" => " ",
        "up" => "\u{1b}[A",
        "down" => "\u{1b}[B",
        "right" => "\u{1b}[C",
        "left" => "\u{1b}[D",
        _ => return None,
    })
}

/// A command's result. On failure `error` is the error code (its text is the desktop's `error.*`).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResult {
    pub ok: bool,
    /// The new task, for a command that made one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The pull request's address ([`Command::CreatePr`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// What the error's text names (`{base}`, `{files}`): only the code would leave a phone with the bare placeholders.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub params: std::collections::BTreeMap<String, String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which answers fit a form's question: the cases the desktop and the phones read too.
    #[test]
    fn form_answers_fit_as_the_contract_says() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mobile/contract/behavior.json");
        let contract: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let cases = contract["forms"]["fits"].as_array().unwrap();
        for case in cases {
            let question: Question = serde_json::from_value(case["question"].clone()).unwrap();
            let answer: FormAnswer = serde_json::from_value(case["answer"].clone()).unwrap();
            assert_eq!(answer.fits(&question), case["out"], "{}", case["name"]);
        }
        assert!(cases.len() > 5);
    }

    /// The agent errors in the phones' timeline cases read here and write back as they are: what this computer sends
    /// is what the phones were tested with.
    #[test]
    fn agent_errors_match_the_contract() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mobile/contract/behavior.json");
        let contract: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let samples: Vec<&serde_json::Value> = contract["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|case| case["events"].as_array().unwrap())
            .filter(|e| e["type"] == "agent_error")
            .collect();
        assert!(!samples.is_empty(), "the contract has an agent error");
        for sample in samples {
            let event: TaskEvent = serde_json::from_value(sample.clone()).unwrap();
            assert!(matches!(event.kind, EventKind::AgentError { .. }));
            assert_eq!(&serde_json::to_value(&event).unwrap(), sample);
        }
    }

    #[test]
    fn wire_format() {
        let event = TaskEvent {
            task: TaskId(3),
            seq: 7,
            at: 1,
            kind: EventKind::Tool { agent: 0, tool: "Edit".into(), target: "src/guard.ts".into(), call: None },
        };
        let json = serde_json::to_string(&event).unwrap();
        assert_eq!(json, r#"{"task":3,"seq":7,"at":1,"type":"tool","agent":0,"tool":"Edit","target":"src/guard.ts"}"#);
        assert_eq!(serde_json::from_str::<TaskEvent>(&json).unwrap(), event);

        let cmd: Command = serde_json::from_str(r#"{"type":"answer","task":3,"option":0}"#).unwrap();
        assert_eq!(cmd, Command::Answer { task: TaskId(3), option: 0, prompt: None });
        let cmd: Command = serde_json::from_str(r#"{"type":"create_task","project":"shop","prompt":"x"}"#).unwrap();
        assert!(matches!(cmd, Command::CreateTask { repo: None, .. }));
    }
}
