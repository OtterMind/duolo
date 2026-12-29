//! 电脑和手机之间的消息（端到端加密之前的明文）。约定见 docs/mobile.md。
//!
//! - 字段只增不改；收到不认识的 `type` 时忽略，不报错，所以新旧版本可以互通。
//! - 服务器只转发密文，这里的内容它看不到。
//! - `mobile/contract/*.json` 是三端（Rust、Swift、Kotlin）共用的样例，改格式要同时改样例。

use serde::{Deserialize, Serialize};

use crate::event::{Command, CommandResult, TaskEvent};
use crate::model::TaskId;

/// 消息格式的版本。不兼容的改动才加一。
pub const VERSION: u32 = 1;

/// Decisions ([`crate::Command::is_live`]) only mean something now: one sent earlier than this isn't run (ms). Leaves
/// room for the two clocks disagreeing.
pub const LIVE_COMMAND_TTL_MS: u64 = 5 * 60 * 1000;

/// What a computer can do beyond the first version of these messages, by name (see [`Overview::features`]). Phones grey
/// out what the computer lacks instead of sending it.
pub mod feature {
    /// [`crate::Command::ReviewWith`]: pick the reviewer and what it should look at.
    pub const REVIEW_WITH: &str = "review_with";
    /// [`crate::Command::CancelReview`].
    pub const CANCEL_REVIEW: &str = "cancel_review";
    /// [`crate::Command::SendFindings`]: the computer words the findings sent back to the writer.
    pub const SEND_FINDINGS: &str = "send_findings";
    /// [`crate::Command::SendFindings`] with a `fixer`: another agent takes the task over to fix them.
    pub const SEND_FINDINGS_TO: &str = "send_findings_to";
    /// [`super::PhoneMessage::ReviewRound`]: earlier rounds of a review.
    pub const REVIEW_ROUNDS: &str = "review_rounds";
    /// [`crate::Command::Handoff`]: relay, fork or review with a note.
    pub const HANDOFF: &str = "handoff";
    /// [`crate::Command::DecideFindingSeen`]: a decision on the finding as the user saw it; an older computer takes
    /// [`crate::Command::DecideFinding`].
    pub const DECIDE_SEEN: &str = "decide_seen";
    /// [`super::PhoneMessage::Accounts`], [`crate::Command::ChooseAccount`] and
    /// [`crate::Command::SetAutoSwitchAccount`]: the agents' accounts and their usage.
    pub const ACCOUNTS: &str = "accounts";
    /// [`super::PhoneMessage::Changes`] and [`super::PhoneMessage::FileDiff`]: the files a task changed and their diffs.
    pub const CHANGES: &str = "changes";
    /// [`crate::Command::ResetUsageLimit`]: spending one of an account's usage-limit resets.
    pub const RESET_LIMITS: &str = "reset_limits";

    /// [`crate::Command::FindingsLooked`], and [`super::FindingOverview::looked`].
    pub const FINDINGS_LOOKED: &str = "findings_looked";

    /// Images with [`crate::Command::SendMessage`] and [`crate::Command::CreateTask`], sealed onto the server first.
    pub const IMAGES: &str = "images";

    /// An account for a task: [`crate::Command::CreateTask`] with an `account`, [`crate::Command::SetTaskAccount`],
    /// and [`super::TaskOverview::account_pinned`] (docs/design/task-accounts.md).
    pub const TASK_ACCOUNT: &str = "task_account";
    /// [`crate::Command::RestartAgent`].
    pub const RESTART_AGENT: &str = "restart_agent";
    /// [`crate::Command::SetSurface`].
    pub const SET_SURFACE: &str = "set_surface";
    /// [`crate::Command::CreatePr`] and [`crate::Command::MergeTask`]: delivering a task's changes from a phone.
    pub const DELIVER: &str = "deliver";
    /// A phone mirrors a task's terminal and types into it (`terminal_open` and the rest, docs/mobile.md
    /// "Terminal on the phone"). Turned off in the settings, an open is refused with `terminalOff`.
    pub const TERMINAL: &str = "terminal";
    /// Answers [`super::PhoneMessage::TaskPage`], [`super::PhoneMessage::PlanHistory`] and
    /// [`super::PhoneMessage::Branches`]: what phones reading [`phone::OVERVIEW_WINDOW`] leave out of the overview.
    pub const OVERVIEW_WINDOW: &str = "overview_window";
    /// Reads [`super::PhoneMessage::OverviewAck`]: the next overview waits for the phone to have the last one.
    pub const OVERVIEW_ACK: &str = "overview_ack";
    /// Sends [`super::DesktopMessage::SyncAgain`] to a heartbeat's `sync` with no rows whose rev isn't the one last sent.
    pub const SYNC_AGAIN: &str = "sync_again";
    /// [`super::PhoneMessage::TokenUsage`]: the tokens the agents used. Not in [`ALL`]: only while the token usage
    /// plugin is on.
    pub const TOKEN_USAGE: &str = "token_usage";

    /// A project's repositories ([`super::ProjectOverview::repos`]): a new task in one of them, or across several
    /// ([`crate::Command::CreateTask`]'s `repo` and `repos` by name), each one's branches ([`super::PhoneMessage::Branches`]'s
    /// `repo`). Also a new task's branch name (`branch`).
    pub const MULTI_REPO: &str = "multi_repo";
    /// The models an agent offers ([`super::PhoneMessage::Models`]) and a new task's (`CreateTask::model`).
    pub const TASK_MODEL: &str = "task_model";
    /// [`crate::Command::CreateProject`]: a project added from the phone, a clone's progress in
    /// [`super::Overview::adding`].
    pub const CREATE_PROJECT: &str = "create_project";
    /// The branch each repository of a new task starts from ([`crate::Command::CreateTask`]'s `bases`), and each
    /// repository's default ([`super::ProjectOverview::repo_bases`]).
    pub const REPO_BASES: &str = "repo_bases";
    /// More ways to add a project from a phone: several repositories cloned as one ([`crate::Command::CreateProject`]'s
    /// `urls`), or a folder on the computer (`path`), found by browsing it ([`super::PhoneMessage::Folders`]).
    pub const PROJECT_SOURCES: &str = "project_sources";

    /// The messages an agent has not read yet ([`super::TaskOverview::unread`]), and what can be done with them:
    /// [`crate::Command::WithdrawMessage`], [`crate::Command::SendMessageNow`], and `Interrupt`'s `keep`.
    pub const WAITING_MESSAGES: &str = "waiting_messages";

    /// Everything this version can do, in the overview.
    pub const ALL: &[&str] = &[
        REVIEW_WITH,
        CANCEL_REVIEW,
        SEND_FINDINGS,
        SEND_FINDINGS_TO,
        REVIEW_ROUNDS,
        HANDOFF,
        ACCOUNTS,
        DECIDE_SEEN,
        CHANGES,
        IMAGES,
        RESET_LIMITS,
        FINDINGS_LOOKED,
        TASK_ACCOUNT,
        RESTART_AGENT,
        OVERVIEW_WINDOW,
        OVERVIEW_ACK,
        SYNC_AGAIN,
        MULTI_REPO,
        TASK_MODEL,
        CREATE_PROJECT,
        REPO_BASES,
        PROJECT_SOURCES,
        SET_SURFACE,
        TERMINAL,
        DELIVER,
        WAITING_MESSAGES,
    ];

    /// What phones say they can read (`PhoneMessage::Sync::features`).
    pub mod phone {
        /// A push that sums up several (`Notice::reason` = `summary`, `task` 0).
        pub const SUMMARY: &str = "summary";
        /// Notifications use a separate key that cannot open relay messages.
        pub const PUSH_KEY: &str = "push_key";
        /// [`super::super::DesktopMessage::OverviewPatch`]: only what changed in the overview.
        pub const OVERVIEW_PATCH: &str = "overview_patch";
        /// An overview of a bounded window of tasks, each cut to what the list shows (docs/design/overview-size.md):
        /// the rest is asked for ([`super::super::PhoneMessage::TaskPage`] and the like).
        pub const OVERVIEW_WINDOW: &str = "overview_window";
        /// Messages past a few KB deflated before they are sealed (a body starting with 2, not 1).
        pub const DEFLATE: &str = "deflate";
        /// Says it has each overview ([`super::super::PhoneMessage::OverviewAck`]) to a computer with
        /// [`super::OVERVIEW_ACK`].
        pub const OVERVIEW_ACK: &str = "overview_ack";
        /// Says in each `sync` the tasks it keeps outside the window and their versions
        /// ([`super::super::PhoneMessage::Sync`]'s `older`), all of them.
        pub const OLDER_VERSIONS: &str = "older_versions";
        /// To a computer with [`super::SYNC_AGAIN`], the heartbeat's `sync` has only the rev (no `rows`): it syncs in
        /// full when told to ([`super::super::DesktopMessage::SyncAgain`]).
        pub const SYNC_AGAIN: &str = "sync_again";
    }
}

/// 其他命令最多晚到多久（毫秒），和服务器离线信箱的保存时间一致。
/// 电脑记住执行过的命令编号要比这更久，这样同一条命令不会执行两次。
pub const COMMAND_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// 一条消息和它的格式版本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Packet<T> {
    pub v: u32,
    #[serde(flatten)]
    pub message: T,
}

impl<T> Packet<T> {
    pub fn new(message: T) -> Self {
        Self { v: VERSION, message }
    }
}

/// 手机发给电脑的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum PhoneMessage {
    /// 要一份最新的总览（打开应用、重新连上时）。
    Sync {
        /// 手机已保存的版本。相同就不用重发；旧手机不带这个字段。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rev: Option<u64>,
        /// What this phone can read beyond the first version (`feature::phone`); old phones don't send it, and old
        /// computers ignore it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        features: Vec<String>,
        /// The tasks whose new events this phone wants pushed (the one open, Duolo Bot's); sent again when it opens or
        /// leaves one. Old phones don't send it and get every task's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        watching: Option<Vec<TaskId>>,
        /// The version of each task in the overview this phone has ([`TaskOverview::v`]): when the computer no longer
        /// knows what it last sent (it restarted, or the phone was away), it sends only the rows that differ. Only
        /// phones reading [`feature::phone::OVERVIEW_WINDOW`] send it; left out of the heartbeat's syncs to a computer
        /// with [`feature::SYNC_AGAIN`] (docs/design/push-pacing.md, P6).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rows: Vec<RowVersion>,
        /// The version of each task this phone keeps outside the window, the latest 2048 at most: what the computer
        /// patches it with goes by this, not by what it took it to have given it (docs/design/push-pacing.md, P5). Only
        /// phones reading [`feature::phone::OLDER_VERSIONS`] send it, and theirs is all they keep (empty: none); left
        /// out of the heartbeat's syncs, which don't change what the computer takes it to keep.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        older: Option<Vec<RowVersion>>,
        /// The tasks the plan history gave this phone only the state of ([`DesktopMessage::PlanHistory`]), by id; with
        /// the rows in `older`, 2048 at most.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        older_states: std::collections::BTreeMap<String, TaskState>,
        /// How many issues those of them in [`TaskState::Issues`] found, as the plan history gave them, by id.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        older_issues: std::collections::BTreeMap<String, u32>,
    },
    /// A task's events after the `after`-th (a task opened, or a gap found). Answered with [`DesktopMessage::Events`];
    /// `request` is the phone's name for it, given back on the first page: an answer, not events pushed meanwhile. Older
    /// phones don't send it, older computers don't give it back.
    Fetch {
        task: TaskId,
        after: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// An earlier round of the task's review (see [`ReviewOverview::earlier`]); answered with
    /// [`DesktopMessage::ReviewRound`]. Only sent to computers with [`feature::REVIEW_ROUNDS`]. `request` is the
    /// phone's name for it, given back on the answer, as for every request below that has one; older phones don't
    /// send it, older computers don't give it back.
    ReviewRound {
        task: TaskId,
        round: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The agents' accounts and their usage, answered with [`DesktopMessage::Accounts`] (once from what the computer
    /// knows, again when it has checked). `force` skips the usage cache (the user pulled to refresh). Only sent to
    /// computers with [`feature::ACCOUNTS`].
    Accounts {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force: bool,
        /// The phone's name for this request, given back on both answers ([`AccountsOverview::request`]): which
        /// answers are this request's. Old phones don't send it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The files a task changed, answered with [`DesktopMessage::Changes`]. Only sent to computers with
    /// [`feature::CHANGES`].
    Changes {
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Tasks left out of the overview's window, newest first, after `before` (the oldest the phone has); `project`
    /// only that project's. Answered with [`DesktopMessage::TaskPage`]. Only sent to computers with
    /// [`feature::OVERVIEW_WINDOW`]. `request` is the phone's name for it, given back on the answer: the phone drops
    /// one asked before it started the pages over.
    TaskPage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<TaskCursor>,
        #[serde(default)]
        limit: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Plans left out of the overview, newest first, created before `before` (the oldest the phone has; with
    /// `before_id`, its id: plans made in the same millisecond come by their ids). Answered with
    /// [`DesktopMessage::PlanHistory`]; `request` as [`PhoneMessage::TaskPage`]'s.
    PlanHistory {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before_id: Option<u64>,
        #[serde(default)]
        limit: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// A project's branches, for a new task's base: its repository `repo`'s (by name, [`feature::MULTI_REPO`]), else
    /// the project's. Answered with [`DesktopMessage::Branches`].
    Branches {
        project: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The models `agent` offers ([`feature::TASK_MODEL`]), as last listed. Answered with [`DesktopMessage::Models`].
    Models {
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The icon of an agent the phone has none of built in, whose [`AgentOption::icon`] it hasn't kept. Answered with
    /// [`DesktopMessage::AgentIcon`], or not at all when the computer has no such icon. `icon` is the hash wanted: the
    /// same agent may be added with another icon on this computer and on a remote host.
    AgentIcon {
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The folders in `path` on the computer, to add one as a project ([`feature::PROJECT_SOURCES`]); none: the user's
    /// home folder. Answered with [`DesktopMessage::Folders`]; `request` as [`PhoneMessage::TaskPage`]'s.
    Folders {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The phone has the overview at `rev` (whole or patched): the computer sends the next one only then, so a phone on
    /// a slow network gets them as fast as it takes them (docs/design/push-pacing.md, P2). Only to computers with
    /// [`feature::OVERVIEW_ACK`].
    OverviewAck { rev: u64 },
    /// One file's diff, answered with [`DesktopMessage::FileDiff`]; `from` and `to` are the [`ChangesOverview`]'s.
    FileDiff {
        task: TaskId,
        from: String,
        to: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The tokens the agents used in the last `days` days, answered with [`DesktopMessage::TokenUsage`]. `offset` is
    /// the phone's UTC offset in minutes, where its days start. Only sent to computers with [`feature::TOKEN_USAGE`].
    TokenUsage {
        days: u32,
        #[serde(default)]
        offset: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// 执行一条命令。`id` 由手机生成，同一个编号只执行一次；`at` 是发出的时间（Unix 毫秒）。
    Command { id: String, at: u64, command: Command },
}

/// 电脑发给手机的。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum DesktopMessage {
    /// 总览，整份替换手机上的。Boxed: much bigger than the other messages.
    Overview(Box<Overview>),
    /// What changed since the overview the phone has ([`OverviewPatch`]); only to phones that read it
    /// ([`feature::phone::OVERVIEW_PATCH`]).
    OverviewPatch(Box<OverviewPatch>),
    /// A task's events, their seqs in a row; `latest` the seq of the computer's last one, asked for next when short of
    /// it. `request`: the [`PhoneMessage::Fetch`] this answers; none for events pushed.
    Events {
        task: TaskId,
        events: Vec<TaskEvent>,
        latest: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// 最近一次审阅的全文（Markdown）。
    Review { task: TaskId, finished_at: u64, output: String },
    /// 命令的结果。
    Result { id: String, result: CommandResult },
    /// 推送通知的内容：经服务器交给苹果、谷歌的推送服务，手机解开后显示（不走转发的连接）。
    Notify(Notice),
    /// A round of the task's review, with its full text; `review` is None when the computer no longer keeps it.
    ReviewRound {
        task: TaskId,
        round: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review: Option<ReviewOverview>,
        #[serde(default)]
        output: String,
        /// The host the task is on couldn't be asked now (not connected, not answering): not that the round is gone.
        /// Phones keep nothing and may ask again. Old phones read it as gone.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unavailable: bool,
        /// The request's `request`, as on the answers below that have one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The agents' accounts and their usage; phones keep the one with the latest `at`.
    Accounts(Box<AccountsOverview>),
    /// The tokens the agents used ([`PhoneMessage::TokenUsage`]), with its `request`.
    TokenUsage(Box<crate::tokens::TokenReport>),
    /// The files a task changed, or the error code saying why they couldn't be read.
    Changes {
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        changes: Option<ChangesOverview>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// One file's diff (`path` and `to` as asked), or the error code saying why it couldn't be read.
    FileDiff {
        task: TaskId,
        path: String,
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<FileDiffOverview>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Tasks left out of the overview's window ([`PhoneMessage::TaskPage`]), cut as the window's are; `more` when
    /// there are older ones still. `rev` is the overview's they were read from: phones keep a task as a later patch
    /// had it (or gone) over this.
    TaskPage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        #[serde(default)]
        tasks: Vec<TaskOverview>,
        #[serde(default)]
        more: bool,
        #[serde(default, skip_serializing_if = "is_zero_u64")]
        rev: u64,
        /// The request's `request`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// Plans left out of the overview ([`PhoneMessage::PlanHistory`]); `more` when there are older ones still. `tasks`
    /// are their tasks not in the window, cut as its rows are, so phones tell how far each plan got; `states` the
    /// states of those that didn't fit the page, by task id (one gone from the computer is in neither: closed), and
    /// `issues` how many issues those in `issues` found ([`TaskOverview::issues`]); `rev` as
    /// [`DesktopMessage::TaskPage`]'s.
    PlanHistory {
        #[serde(default)]
        plans: Vec<PlanOverview>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tasks: Vec<TaskOverview>,
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        states: std::collections::BTreeMap<String, TaskState>,
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        issues: std::collections::BTreeMap<String, u32>,
        #[serde(default)]
        more: bool,
        #[serde(default, skip_serializing_if = "is_zero_u64")]
        rev: u64,
        /// The request's `request`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// An agent's icon ([`PhoneMessage::AgentIcon`]).
    AgentIcon(AgentIconOverview),
    /// The models an agent offers ([`PhoneMessage::Models`]); none when it lists none.
    Models {
        agent: String,
        #[serde(default)]
        models: Vec<ModelOverview>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The folders in a folder of the computer ([`PhoneMessage::Folders`]), by name; `parent` the one above it (none
    /// at the top), `error` an error code when it can't be read (gone, not allowed).
    Folders {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        #[serde(default)]
        folders: Vec<FolderEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// A project's branches ([`PhoneMessage::Branches`]); none when the project is gone.
    Branches {
        project: String,
        /// The repository they are of, as asked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
        #[serde(default)]
        branch: String,
        #[serde(default)]
        branches: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The overview the phone said it has in a heartbeat's `sync` isn't the one last sent to it: it syncs again in full,
    /// with its rows ([`feature::SYNC_AGAIN`]).
    SyncAgain,
}

/// A task in the overview a phone has, and its version there ([`TaskOverview::v`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowVersion {
    pub id: TaskId,
    pub v: String,
}

/// Where a page of older tasks starts: after the task `id` last updated at `at`, in the order newest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCursor {
    pub at: u64,
    pub id: TaskId,
}

/// The files a task changed against where it branched off, uncommitted changes and new files included. Shaped like the
/// desktop's, so a remote host's answer is read as it is.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesOverview {
    /// The commit it's counted from; passed back to read a file's diff.
    pub from: String,
    /// What it's counted to (the worktree as it is now); passed back to read a file's diff.
    pub to: String,
    #[serde(default)]
    pub files: Vec<FileChangeOverview>,
    /// Files changed but not listed (too many, or more than a message holds).
    #[serde(default)]
    pub more: u32,
    /// The worktree has changes not committed yet.
    #[serde(default)]
    pub uncommitted: bool,
    /// Commits on the task's branch since it branched off.
    #[serde(default)]
    pub commits: u32,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeOverview {
    /// From the repository's root, with `/`; a deleted file's old path.
    pub path: String,
    /// The path before it was renamed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    /// `added`, `modified`, `deleted` or `renamed`.
    pub kind: String,
    #[serde(default)]
    pub insertions: u32,
    #[serde(default)]
    pub deletions: u32,
    /// Binary: no lines to count or show.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
}

/// One file's diff.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffOverview {
    #[serde(default)]
    pub hunks: Vec<HunkOverview>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
    /// The file is too big to diff.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub too_large: bool,
    /// Lines past what was sent are left out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HunkOverview {
    /// What git shows after the `@@` (the function it's in), maybe empty.
    #[serde(default)]
    pub section: String,
    pub old_start: u32,
    pub new_start: u32,
    #[serde(default)]
    pub lines: Vec<DiffLineOverview>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLineOverview {
    /// `context`, `added` or `deleted`.
    pub kind: String,
    /// The line's number in the old file; none for an added line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<u32>,
    /// The line's number in the new file; none for a deleted line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<u32>,
    #[serde(default)]
    pub text: String,
}

/// The accounts of this computer's agents, as the phone's "AI accounts" page shows them.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountsOverview {
    /// When it was put together (Unix milliseconds).
    pub at: u64,
    /// Switch to the next account when one runs out.
    #[serde(default)]
    pub auto_switch: bool,
    /// Agents that can have more than one account, in the computer's order.
    #[serde(default)]
    pub agents: Vec<AgentAccounts>,
    /// The request it answers ([`PhoneMessage::Accounts`]'s `request`). Old computers don't send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// The answer once sign-ins and usage were checked, not the one from what was known at once: the last answer to
    /// its request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checked: bool,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccounts {
    pub agent: AgentOption,
    /// Whether usage can be read for this agent.
    #[serde(default)]
    pub usage: bool,
    #[serde(default)]
    pub accounts: Vec<AccountOverview>,
}

/// One account. Its folder stays on the computer: `id` is a hash of it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountOverview {
    /// Stable across restarts; empty for the default account.
    pub id: String,
    /// `default`, `duolo`, or the other app's name.
    pub source: String,
    /// The name the user gave it on the desktop, shown instead of the email.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Its number when neither is known ("Account 2"), whatever its place in the list. Absent from an older desktop:
    /// its place then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    /// The user left it out of switching automatically.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub email: String,
    /// Unknown when the agent can't tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_in: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chosen: bool,
    /// Running agents that use it now.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub in_use: u32,
    /// When it ran out and was switched away from (Unix milliseconds); auto-switch skips it for an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exhausted_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Shortest window first, per-model ones last; empty until checked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<UsageWindowOverview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<ExtraUsageOverview>,
    /// Codex: usage resets left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_credits: Option<u32>,
    /// When the subscription renews (Unix milliseconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renews_at: Option<u64>,
    /// When the usage shown was read (Unix milliseconds); absent while it is being checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<u64>,
    /// Why the last check failed: `signedOut`, `expired` (updates the next time the agent runs) or `failed`. Phones
    /// show nothing for one they don't know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// A usage window, worked out like the desktop's (`UsageWindowView`).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindowOverview {
    /// 300 is five hours, 10080 a week.
    pub minutes: u32,
    /// Counts only this model; absent for all models together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// 0–100.
    pub percent: f64,
    /// Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
    /// `normal`, `warning` (from 80%) or `critical` (from 95%).
    pub level: String,
    /// At this pace it runs out then (Unix milliseconds), before it resets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_out_at: Option<u64>,
}

/// Usage paid for beyond the plan.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ExtraUsageOverview {
    /// Spent this month, and the cap.
    Spend {
        currency: String,
        spent: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<f64>,
    },
    /// Credits bought.
    Credits {
        balance: f64,
        #[serde(default)]
        unlimited: bool,
    },
    /// Money paid in ahead and left (DeepSeek, Kimi). Phones that don't know it show nothing.
    Balance { currency: String, balance: f64 },
}

/// 一条推送通知：哪个任务、现在什么状态、显示哪句话。文字由手机按自己的语言拼（`state.<code>`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub task: TaskId,
    pub project: String,
    pub title: String,
    #[serde(default)]
    pub untitled: bool,
    pub state: TaskState,
    /// 审出的问题数（`state` 是 `issues` 时，文案里要用）。
    #[serde(default)]
    pub issues: u32,
    /// 在等的提示、审阅的结论或最后一句话（已经截短）；没有时为空。
    #[serde(default)]
    pub text: String,
    /// Why (see [`NoticeReason`]): phones pick the level and where a tap goes by it. Empty from old computers: phones
    /// go by `state`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// The plan waiting for approval (`reason` = `plan`), to open it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<u64>,
    /// Every item of the plan is an action whose risk is `read` or `reversible`: no task to create or continue, no
    /// automation, no unknown action. Only such a plan may be approved from the lock screen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan_safe: bool,
    /// How many things wait for the user on this computer, for the app icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<u32>,
    /// When the computer wrote it (Unix milliseconds): the newest count per computer wins.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub at: u64,
    /// The review round it is about (`reason` = `reviewed` / `decide`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub round: u32,
    /// A summary (`reason` = `summary`): how many tasks are done and how many wait for the user.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub done: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub waiting: u32,
    /// The things it is about ([`TaskOverview::waiting`]); empty for a plain state change, judged by the task's state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
}

/// Why a push was sent ([`Notice::reason`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoticeReason {
    /// The agent asks the user to pick or confirm.
    Prompt,
    /// Duolo Bot drafted a plan to approve.
    Plan,
    /// Duolo Bot asks the user to pick.
    Ask,
    /// The writer declined review findings: the user decides.
    Decide,
    Crashed,
    ReviewFailed,
    Written,
    Reviewed,
    /// Several at once, summed up.
    Summary,
    /// Its agent ran out of usage on every account and waits for it to come back.
    Quota,
}

impl NoticeReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::Prompt => "prompt",
            Self::Plan => "plan",
            Self::Ask => "ask",
            Self::Decide => "decide",
            Self::Crashed => "crashed",
            Self::ReviewFailed => "reviewFailed",
            Self::Written => "written",
            Self::Reviewed => "reviewed",
            Self::Summary => "summary",
            Self::Quota => "quota",
        }
    }

    /// The reason for a reminder that came from a state change alone.
    pub fn of_state(state: TaskState) -> Self {
        match state {
            TaskState::NeedsYou => Self::Prompt,
            TaskState::Crashed => Self::Crashed,
            TaskState::ReviewFailed => Self::ReviewFailed,
            TaskState::Passed | TaskState::Issues | TaskState::Reviewed => Self::Reviewed,
            _ => Self::Written,
        }
    }
}

/// 列表页需要的全部内容。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    /// 每次变化加一；比手机上的旧就忽略（消息可能乱序到达）。应用重启后用当前时间接着往上走。
    pub rev: u64,
    #[serde(default)]
    pub projects: Vec<ProjectOverview>,
    #[serde(default)]
    pub tasks: Vec<TaskOverview>,
    /// 能用来写和审的 Agent。
    #[serde(default)]
    pub agents: Vec<AgentOption>,
    /// 默认谁写、谁审（Agent 的种类）。
    #[serde(default)]
    pub writer: String,
    #[serde(default)]
    pub reviewer: String,
    /// Reviews were a plugin for a while, and this said it was off. They are always there now: never sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reviews_disabled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automations_disabled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dispatch_disabled: bool,
    /// 电脑上的语音设置，手机说话时照着用。
    #[serde(default)]
    pub voice: VoiceOverview,
    /// 调度 bot 的任务：手机把它置顶，不放进任务列表；还没打开过调度时没有（见 `crate::dispatch`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<TaskId>,
    /// bot 拆出来的方案，按提出的先后；手机按时间插进和 bot 的对话。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<PlanOverview>,
    /// 定时任务，手机上看、暂停、立即运行。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automations: Vec<AutomationOverview>,
    /// What the bot can do and the follow-ups it set, for the + by its input (the same content as the desktop's
    /// "What it can do"). Only while dispatch is on and the bot exists. Old phones ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_home: Option<BotHomeOverview>,
    /// The bot asks you to pick one of a few options (see [`crate::BotAsk`]): one more thing waiting for you. Old phones ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_ask: Option<BotAskOverview>,
    /// Legacy desktop colors. New hosts omit this field and phones choose their own appearance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<PhoneTheme>,
    /// What this computer can do beyond the first version, by name ([`feature`]); phones grey out the rest and say
    /// the computer is too old. Old computers don't send it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// How many things wait for the user on this computer and its hosts, counted from the tasks' [`TaskOverview::waiting`]
    /// ([`crate::pending::count`]): the app icon's number, the same as a push's [`Notice::badge`]. Old computers don't
    /// send it, and phones count for themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<u32>,
    /// When [`Overview::badge`] was counted (the computer's Unix milliseconds), to keep the newer of it and a push's.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub badge_at: u64,
    /// Source time of the waiting keys and task states used to withdraw notifications.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub notice_at: u64,
    /// A window ([`feature::phone::OVERVIEW_WINDOW`]): how many tasks of each project (by id) were left out of it,
    /// read with [`PhoneMessage::TaskPage`]. Absent in a whole overview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub older: Option<std::collections::BTreeMap<String, u32>>,
    /// A window: how many plans were left out of it, read with [`PhoneMessage::PlanHistory`].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub older_plans: u32,
    /// Projects being added from a phone ([`crate::Command::CreateProject`]): a clone's progress, or why it failed.
    /// A project that is added leaves the list; a failure stays a while.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adding: Vec<AddingProject>,
}

/// A project being added ([`Overview::adding`]).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddingProject {
    /// The folder it goes to (under the computer's projects folder).
    pub name: String,
    /// What is cloned; absent for a new empty folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// How far the clone is (0–100), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    /// Why it failed (already in the computer's language); absent while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A folder on the computer ([`DesktopMessage::Folders`]).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderEntry {
    pub name: String,
    /// Its whole path, as sent back to browse into it or add it ([`crate::Command::CreateProject`]'s `path`).
    pub path: String,
    /// It is a git repository.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repo: bool,
}

/// A model an agent offers ([`DesktopMessage::Models`]).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOverview {
    /// What the agent takes to pick it ([`crate::Command::CreateTask`]'s `model`).
    pub id: String,
    /// Its name as the agent says it; empty when it gives none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The one used when none is chosen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

/// The bot's home for the phone: capabilities by group (already translated), shortcuts, follow-ups.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotHomeOverview {
    #[serde(default)]
    pub groups: Vec<BotGroupOverview>,
    /// Shortcuts: entry ids.
    #[serde(default)]
    pub quick: Vec<String>,
    #[serde(default)]
    pub wakes: Vec<BotWakeOverview>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotGroupOverview {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub entries: Vec<BotEntryOverview>,
}

/// One capability: picking it fills the input with `say`, or sends it to the bot when `send`. `icon` is a name from the shared set.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotEntryOverview {
    pub id: String,
    pub icon: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub say: String,
    #[serde(default)]
    pub send: bool,
}

/// The bot's question with its options; `at` (Unix milliseconds) tells one question from the next.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAskOverview {
    pub at: u64,
    #[serde(default)]
    pub question: String,
    pub options: Vec<String>,
}

/// A wake-up the bot set for itself; `when` is already worded. The user may cancel it (`cancel_wake`).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotWakeOverview {
    pub id: u64,
    pub message: String,
    pub when: String,
}

/// Legacy palette retained for wire and cached overview compatibility.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneTheme {
    #[serde(default)]
    pub light: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub dark: std::collections::BTreeMap<String, String>,
}

/// 一个定时任务和最近几次的结果。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationOverview {
    pub id: u64,
    pub name: String,
    /// 5 段的 cron，按电脑的时区。
    pub cron: String,
    pub enabled: bool,
    /// 连续失败好几次被自动暂停的。
    #[serde(default)]
    pub auto_paused: bool,
    /// 下一次（Unix 毫秒）；暂停了、时间表写错了没有。
    #[serde(default)]
    pub next_run_at: Option<u64>,
    /// 每次在哪个项目里新建任务（项目名）；不针对哪个项目的没有。
    #[serde(default)]
    pub project: Option<String>,
    /// 每次发进的已有任务。
    #[serde(default)]
    pub task: Option<TaskId>,
    #[serde(default)]
    pub prompt: String,
    /// Every run the desktop keeps (20), newest first; only the newest 5 carry their `summary`.
    #[serde(default)]
    pub runs: Vec<AutomationRunOverview>,
}

/// 定时任务的一次执行。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationRunOverview {
    /// 按时间表本该执行的时间，立即运行时是点的时间（Unix 毫秒）。
    pub at: u64,
    /// 建的（发进的）任务。
    #[serde(default)]
    pub task: Option<TaskId>,
    /// `ok`, `attention`, `failed`, `waiting` (see `automation.result.*`); `running` while its agent works on it;
    /// `stopped` when it will get no result (its task closed first, or a later run went into it); `skipped` when it
    /// did not run (why in `reason`, see `automation.skip.*`); `error` when no task was started. Unknown ones read as
    /// `running`.
    pub status: String,
    #[serde(default)]
    pub reason: Option<String>,
    /// What its agent reported (or its last message); empty on all but the newest 5 runs.
    #[serde(default)]
    pub summary: String,
}

/// 调度 bot 拆出来的方案。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanOverview {
    pub id: u64,
    pub title: String,
    /// Unix 毫秒。
    pub created_at: u64,
    pub items: Vec<PlanItemOverview>,
    /// 新建、删除的定时任务。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automations: Vec<PlanAutomationOverview>,
    /// Generic actions (clean, archive…), after tasks and automations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PlanActionOverview>,
    /// Actions the bot ran on its own under the settings, not a plan waiting for approval.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct: bool,
    /// Started without approval because the autonomy setting allowed it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
    #[serde(default)]
    pub agreement: Option<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    /// `proposed`（等你批准）、`approved`、`discarded`。
    pub status: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItemOverview {
    pub title: String,
    /// 项目名；接着做已有任务时是那个任务的项目。
    #[serde(default)]
    pub project: Option<String>,
    /// 接着做的已有任务。
    #[serde(default)]
    pub task: Option<TaskId>,
    pub writer: AgentOption,
    pub reviewer: AgentOption,
    /// 写完要不要审。
    #[serde(default = "yes")]
    pub review: bool,
    #[serde(default)]
    pub files: Vec<String>,
    /// 批准后建好的任务。
    #[serde(default)]
    pub created: Option<TaskId>,
    /// 交给写代码的 Agent 的需求，批准前看清楚要做什么。只在等批准时带上，太长的截断。
    #[serde(default)]
    pub prompt: Option<String>,
    /// 为什么（不）审阅。只在等批准时带上。
    #[serde(default)]
    pub review_note: Option<String>,
    /// Unticked when approved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

/// One action in a plan: the title and detail the desktop already wrote (translated); phones show them as is.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanActionOverview {
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    /// The task it concerns.
    #[serde(default)]
    pub task: Option<TaskId>,
    /// `read`, `reversible`, `hard`, `external`; None for an unknown action.
    #[serde(default)]
    pub risk: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    /// Once run: `done`, `failed`, `skipped`.
    #[serde(default)]
    pub status: Option<String>,
    /// What was done, or why it failed.
    #[serde(default)]
    pub note: String,
}

/// 方案里的一个定时任务：新建，或者删除（`remove`，这时名字和时间表是那个定时任务现在的）。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanAutomationOverview {
    #[serde(default)]
    pub remove: bool,
    pub name: String,
    /// 5 段的 cron，按电脑的时区。
    pub cron: String,
    /// 每次在哪个项目里新建任务（项目名）。
    #[serde(default)]
    pub project: Option<String>,
    /// 每次发进的已有任务。
    #[serde(default)]
    pub task: Option<TaskId>,
    /// 接下来几次的时间（Unix 毫秒），批准前看清楚时间表写得对不对。
    #[serde(default)]
    pub next_runs: Vec<u64>,
    /// 每次交给 Agent 的需求。只在等批准时带上，太长的截断。
    #[serde(default)]
    pub prompt: Option<String>,
    /// 批准后建好的定时任务编号。
    #[serde(default)]
    pub created: Option<u64>,
    /// Unticked when approved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

fn yes() -> bool {
    true
}

/// 语音设置：要认准的词、说完后是否整理成指令（电脑端设置 → 语音）。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceOverview {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    #[serde(default)]
    pub organize: bool,
    #[serde(default)]
    pub words: Vec<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOption {
    pub kind: String,
    pub name: String,
    /// 图标的颜色（插件的 `icon_color`）；没有时用文字的颜色。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Whether it can review in the background (`Engine::reviews_in_background`); unknown from old computers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviews: Option<bool>,
    /// In [`Overview::agents`]: installed only on a remote host, not on this computer. Offered for new tasks there, never
    /// for this computer's tasks; a remote task's candidates are its project's [`ProjectOverview::agents`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub elsewhere: bool,
    /// For an agent added in the computer's Settings, whose icon no phone has built in: a short hash of its
    /// [`AgentIconOverview`]. A phone that hasn't kept that one asks for it ([`PhoneMessage::AgentIcon`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// An agent's icon as plain shapes, drawn in its color ([`AgentOption::color`]) and fitted into the space it has. Made
/// from the plugin's `icon.svg` by `duolo_agent::icon`, the same way as the icons built into the phone apps.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentIconOverview {
    pub kind: String,
    /// The hash [`AgentOption::icon`] gives.
    pub icon: String,
    /// The drawing's box, from 0, 0.
    pub width: f64,
    pub height: f64,
    /// Painted in order.
    pub paths: Vec<IconPath>,
    /// The [`PhoneMessage::AgentIcon`] this answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

/// One shape of an [`AgentIconOverview`].
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IconPath {
    /// SVG path data.
    pub d: String,
    /// Stroked this wide; filled when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<f64>,
    /// A stroke's line ends: `butt`, `round` or `square`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap: Option<String>,
    /// Filled by the even-odd rule instead of non-zero.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub even_odd: bool,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectOverview {
    pub id: String,
    pub name: String,
    /// 新任务默认从哪个分支开始。
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub branches: Vec<String>,
    /// The remote host the project is on, by name (a WSL distro, "Ubuntu"); absent for the desktop itself. Its tasks'
    /// numbers are the desktop's own for them (docs/design/wsl-host.md, section 9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// What the computer can do ([`Overview::features`]) but the project's host can't: phones grey those out on its
    /// tasks and say the host is too old.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    /// The agents installed on the project's remote host, as it knows them (whether each reviews); a remote task's
    /// reviewer and handoff candidates. Empty for this computer's projects: theirs are [`Overview::agents`] not
    /// [`AgentOption::elsewhere`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<Vec<AgentOption>>,
    /// The repositories in it, by their folder there, when it holds several ([`feature::MULTI_REPO`]): a new task's
    /// main one and the others it changes too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<String>,
    /// The branch new tasks start from in some of `repos`, by name (project settings, [`feature::REPO_BASES`]); one
    /// not here starts from the one checked out in it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub repo_bases: std::collections::BTreeMap<String, String>,
    /// Quick tasks (no project, no git): listed apart and named in the phone's language.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quick: bool,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskOverview {
    pub id: TaskId,
    pub project: String,
    /// The remote host the task runs on, by name; absent for the desktop itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub title: String,
    /// 还没有需求的空白任务，界面按当前语言显示为"新任务"。
    #[serde(default)]
    pub untitled: bool,
    #[serde(default)]
    pub branch: String,
    /// 写代码的 Agent 的状态码，和 [`crate::EventKind::Status`] 一致。
    pub status: String,
    /// 列表上显示的状态，由电脑算好（[`TaskState::of`]），手机不用自己推导。
    #[serde(default)]
    pub state: TaskState,
    /// 改的是项目里的哪个仓库（相对项目文件夹的路径）；项目本身就是仓库时为空。
    #[serde(default)]
    pub repo: String,
    pub writer: AgentOption,
    pub reviewer: AgentOption,
    /// 最近一次有动静的时间（Unix 毫秒），列表按它排。
    pub updated_at: u64,
    /// 现在这个状态从什么时候开始（Unix 毫秒）。
    #[serde(default)]
    pub since: u64,
    /// 最后一句对话，列表第二行显示。
    #[serde(default)]
    pub last: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<PromptOverview>,
    /// 正在审阅时的开始时间（Unix 毫秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewing_since: Option<u64>,
    /// The running review, by the number of its `review_started` event: [`crate::Command::CancelReview`] names it, so
    /// a late stop doesn't stop the next one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_run: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewOverview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<DiffOverview>,
    /// 最后一条事件的编号。
    #[serde(default)]
    pub seq: u64,
    /// 在等用户、可是认不出要选什么（没有 `prompt`）时，终端底部的画面：手机照着它按键回答（[`crate::Command::PressKeys`]）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
    /// 由哪个定时任务建的（定时任务的名字），列表上带个时钟标记。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<String>,
    /// Runs in the project folder itself (no git worktree): it can only be relayed, not reviewed or forked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_place: bool,
    /// Agents that worked on it before and would pick their own conversation back up when relayed to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resumable: Vec<String>,
    /// The account its writer uses ([`AccountOverview::id`]): the one it started with while it runs, the chosen one
    /// otherwise. Absent when its agent has no accounts to pick from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The writer has its own account for the next launch ([`feature::TASK_ACCOUNT`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub account_pinned: bool,
    /// The saved account token, which can differ from the running account after Switch Later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_account: Option<String>,
    /// How many times its writer was given work (a message, a start) since Duolo started; a relay names the one the
    /// user saw ([`crate::HandoffSeen::turn`]), so a message sent meanwhile isn't cut short.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub turn: u64,
    /// What it waits on the user for, one key per thing, each naming its version (a prompt's event, a plan, a finding
    /// and the writer's reply to it): the same keys a push names ([`Notice::keys`]), so a phone withdraws a
    /// notification once none of its keys is left. Old computers don't send it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<String>,
    /// Duolo can't read what its writer says (an agent in the terminal whose record it doesn't read): the
    /// conversation has only what was sent to it, and phones say so. Old computers don't send it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replies_unseen: bool,
    /// Chat mode: the user's messages its writer has not read yet, in the order they go. They are not in the
    /// conversation. Old computers don't send it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<UnreadMessage>,
    /// The row's version in a window ([`feature::phone::OVERVIEW_WINDOW`]): a hash of the task as the computer has it,
    /// whatever was cut from the row, so it changes when what was left out does. Absent in a whole overview.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub v: String,
}

/// See [`TaskOverview::unread`].
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UnreadMessage {
    /// Which one, for [`crate::Command::WithdrawMessage`] and [`crate::Command::SendMessageNow`].
    pub id: u64,
    /// Its beginning ([`UnreadMessage::CHARS`]).
    pub text: String,
    /// How many images go with it.
    #[serde(skip_serializing_if = "is_zero")]
    pub images: u32,
    /// It doesn't go by itself: the user stopped the agent since.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// It can be taken back.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub removable: bool,
}

impl UnreadMessage {
    pub const CHARS: usize = 500;
    /// More of a task's are left out: the overview goes to the phone often.
    pub const MOST: usize = 10;
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptOverview {
    /// 这条提示的事件编号，回答时带回来。
    pub seq: u64,
    pub question: String,
    #[serde(default)]
    pub detail: String,
    pub options: Vec<String>,
    /// A form instead of options: answered with [`crate::Command::AnswerForm`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<crate::Question>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewOverview {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Unix 毫秒。
    pub finished_at: u64,
    pub ok: bool,
    /// `pass`、`issues`、`rework` 或 `unknown`。
    pub verdict: String,
    #[serde(default)]
    pub issues: u32,
    #[serde(default)]
    pub summary: String,
    /// 第几轮，从 1 开始；旧的电脑不发，当成 1。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub round: u32,
    /// 谁审的（Agent 的种类）和为什么审。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// 逐条问题；结论没照格式写时为空，手机只显示整段结论。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<FindingOverview>,
    /// What the user asked the reviewer to look at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    /// The earlier rounds the computer still keeps, oldest first; read one with [`PhoneMessage::ReviewRound`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<u32>,
    /// The base branch this round compared with, when the task has been based on another since: its verdict is not
    /// about the current change, and the task's state doesn't come from it. Older computers don't send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_base: Option<String>,
    /// In a window the findings are left out and only counted here; phones read them with
    /// [`PhoneMessage::ReviewRound`] for [`Self::round`] when they show them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<ReviewBrief>,
}

/// The findings a window's review left out, counted.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewBrief {
    /// How many there are.
    pub findings: u32,
    /// The writer declined to fix them and the user hasn't decided (`awaitsYou` on phones).
    #[serde(default)]
    pub waiting: u32,
    /// Of `waiting`, the ones the user hasn't looked at as they are now.
    #[serde(default)]
    pub unlooked: u32,
    /// The writer answered some: reviewing again is a recheck.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answered: bool,
    /// The version of the findings left out: changes when any of them does, and only then (phones keep the ones they
    /// read for it).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub v: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

/// 审阅的一条问题，和写代码的 Agent 的回应、你的决定。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindingOverview {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    pub id: u32,
    /// `critical`、`suggestion` 或 `style`: P0, P1 and P2.
    pub severity: String,
    #[serde(default)]
    pub location: Option<String>,
    pub text: String,
    /// 改了没有：true 改了，false 不改（理由在 `note`）；还没回应时为 null。
    #[serde(default)]
    pub fixed: Option<bool>,
    #[serde(default)]
    pub note: String,
    /// `accepted`（同意不改）或 `must_fix`（还是要改）。
    #[serde(default)]
    pub decision: Option<String>,
    /// 还要处理：没改，也没有被同意不改。
    #[serde(default)]
    pub open: bool,
    /// Handed to an agent to fix already.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sent: bool,
    /// Handed back, and waiting on the computer to reach the agent (its input box holds a draft, it is starting): not
    /// to be handed back again meanwhile. Older computers leave it out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
    /// Goes back to be fixed by default: P0, or an unverified possible blocker. Older computers leave it out: then
    /// only P0 (`critical`) does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking: Option<bool>,
    /// The user looked at it as it is now and closed the review: it no longer waits in Duolo Bot's list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub looked: bool,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffOverview {
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
}

/// 任务的状态：写代码的 Agent 的状态和审阅结论合在一起。电脑和手机的列表都按它显示，
/// 规则只有这一份；样例在 mobile/contract/behavior.json。文案是 `state.<code>`。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    /// 等你确认。
    NeedsYou,
    /// 审出了必须改的问题。
    Issues,
    ReviewFailed,
    /// Agent 异常退出。
    Crashed,
    Writing,
    Reviewing,
    Passed,
    /// 审完了，但结论里没有判断标记。
    Reviewed,
    /// 写完了，等你下一句。
    Written,
    Ended,
    #[default]
    NotStarted,
}

/// 状态归哪一组：要你处理、进行中、完成。手机按组排序和筛选。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StateGroup {
    Attention,
    Active,
    Done,
}

/// 推导状态要用的审阅结果。时间都是 Unix 毫秒。
#[derive(Debug, Clone, Copy)]
pub struct ReviewFacts<'a> {
    pub ok: bool,
    /// `pass`、`issues` 或 `unknown`。
    pub verdict: &'a str,
    pub finished_at: u64,
}

impl TaskState {
    /// `status` 是写代码的 Agent 的状态码，`since` 是它进入这个状态的时间（不知道时为 0）。
    pub fn of(status: &str, reviewing: bool, review: Option<ReviewFacts<'_>>, since: u64) -> Self {
        match status {
            "needs_input" => return Self::NeedsYou,
            _ if reviewing => return Self::Reviewing,
            "running" => return Self::Writing,
            "failed" => return Self::Crashed,
            _ => {}
        }
        // 审阅之后又接着做了：以前的结论不算数。
        if let Some(review) = review.filter(|r| !(status == "idle" && since > r.finished_at)) {
            return match (review.ok, review.verdict) {
                (false, _) => Self::ReviewFailed,
                // Rework waits for the owner like issues do.
                (true, "issues" | "rework") => Self::Issues,
                (true, "pass") => Self::Passed,
                _ => Self::Reviewed,
            };
        }
        match status {
            "idle" => Self::Written,
            "exited" => Self::Ended,
            _ => Self::NotStarted,
        }
    }

    pub fn group(self) -> StateGroup {
        match self {
            Self::NeedsYou | Self::Issues | Self::ReviewFailed | Self::Crashed => StateGroup::Attention,
            Self::Writing | Self::Reviewing => StateGroup::Active,
            Self::Passed | Self::Reviewed | Self::Written | Self::Ended | Self::NotStarted => StateGroup::Done,
        }
    }
}

impl Command {
    /// 到达时（`now`，Unix 毫秒）是不是已经太晚，不该再执行。
    pub fn is_expired(&self, at: u64, now: u64) -> bool {
        let ttl = if self.is_live() { LIVE_COMMAND_TTL_MS } else { COMMAND_TTL_MS };
        now.saturating_sub(at) > ttl
    }

    /// A decision on what the user sees now (docs/design/mobile-architecture-rules.md, rule 1): phones send it only
    /// while the computer is online and wait for its result, and a late one isn't run. The rest are intents that still
    /// hold later, queued in the offline mailbox. New commands are decisions unless they are plainly intents
    /// (`mobile/contract/wire.json` `commands`).
    pub fn is_live(&self) -> bool {
        !matches!(
            self,
            Self::CreateTask { .. }
                | Self::SendMessage { .. }
                | Self::CloseTask { .. }
                | Self::OpenBot
                | Self::NewBotConversation
        )
    }

    /// The [`feature`] a computer needs to understand it; None for those every version knows.
    pub fn feature(&self) -> Option<&'static str> {
        match self {
            Self::ReviewWith { .. } => Some(feature::REVIEW_WITH),
            Self::CancelReview { .. } => Some(feature::CANCEL_REVIEW),
            Self::SendFindings { fixer: Some(_), .. } => Some(feature::SEND_FINDINGS_TO),
            Self::SendFindings { .. } => Some(feature::SEND_FINDINGS),
            Self::Handoff { .. } => Some(feature::HANDOFF),
            Self::DecideFindingSeen { .. } => Some(feature::DECIDE_SEEN),
            Self::FindingsLooked { .. } => Some(feature::FINDINGS_LOOKED),
            Self::CreateTask { account: Some(_), .. } | Self::SetTaskAccount { .. } => Some(feature::TASK_ACCOUNT),
            Self::RestartAgent { .. } => Some(feature::RESTART_AGENT),
            Self::SetSurface { .. } => Some(feature::SET_SURFACE),
            Self::WithdrawMessage { .. } | Self::SendMessageNow { .. } | Self::Interrupt { keep: true, .. } => {
                Some(feature::WAITING_MESSAGES)
            }
            Self::CreatePr { .. } | Self::MergeTask { .. } => Some(feature::DELIVER),
            Self::SendMessage { images, .. } | Self::CreateTask { images, .. } if !images.is_empty() => {
                Some(feature::IMAGES)
            }
            Self::CreateTask { bases, .. } if !bases.is_empty() => Some(feature::REPO_BASES),
            Self::CreateTask { repo, repos, branch, .. } if repo.is_some() || !repos.is_empty() || branch.is_some() => {
                Some(feature::MULTI_REPO)
            }
            Self::CreateTask { model: Some(_), .. } => Some(feature::TASK_MODEL),
            Self::CreateProject { urls, path, .. } if !urls.is_empty() || path.is_some() => {
                Some(feature::PROJECT_SOURCES)
            }
            Self::CreateProject { .. } => Some(feature::CREATE_PROJECT),
            Self::ChooseAccount { .. } | Self::ChangeAccount { .. } | Self::SetAutoSwitchAccount { .. } => {
                Some(feature::ACCOUNTS)
            }
            _ => None,
        }
    }
}

/// The overview `rev` as a change to the one `base` the phone has (docs/design/realtime-sync.md, B1): the tasks that
/// changed or came, the ones gone, the tasks' order when it changed, and the other fields that changed, each whole
/// (`null` when it went back to its default). A phone without `base` asks for the whole overview (a `sync` with its
/// `rev`). It works on the JSON, so a field added later needs nothing here or on phones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewPatch {
    pub rev: u64,
    pub base: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<Vec<TaskId>>,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub set: serde_json::Map<String, serde_json::Value>,
    /// Tasks gone from the computer, in the window or not. In a window a task in `removed` only left it (it is older
    /// now); phones drop what they keep of a task (its events, reviews, a page's row) only for these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<TaskId>,
    /// `set` holds every field but the tasks: the ones not in it go (a computer that doesn't know what the phone has
    /// sends this, with the rows that differ from the versions the phone gave). Phones read the pages again after it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    /// With `whole`: the phone keeps what it has outside the window and its pages, as it said what it keeps
    /// ([`PhoneMessage::Sync`]'s `older`): the rows of it that differ are in `older_tasks` (docs/design/push-pacing.md,
    /// P5).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_older: bool,
    /// In a window: tasks outside it that changed, cut as its rows are. Phones that have one from a page put it in place
    /// of theirs, and leave out the others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub older_tasks: Vec<TaskOverview>,
}

impl OverviewPatch {
    /// What changed from `base` to `next`.
    pub fn between(base: &Overview, next: &Overview) -> Self {
        use serde_json::Value;
        let (Ok(Value::Object(mut old)), Ok(Value::Object(mut new))) =
            (serde_json::to_value(base), serde_json::to_value(next))
        else {
            unreachable!("an overview serializes to an object")
        };
        let tasks = |map: &mut serde_json::Map<String, Value>| match map.remove("tasks") {
            Some(Value::Array(tasks)) => tasks,
            _ => Vec::new(),
        };
        let (old_tasks, new_tasks) = (tasks(&mut old), tasks(&mut new));
        let id = |task: &Value| task.get("id").and_then(Value::as_u64);
        let old_ids: Vec<Option<u64>> = old_tasks.iter().map(id).collect();
        let new_ids: Vec<Option<u64>> = new_tasks.iter().map(id).collect();
        // By id, so thousands of tasks cost thousands of lookups, not millions of comparisons.
        let old_by_id: std::collections::HashMap<Option<u64>, &Value> =
            old_ids.iter().copied().zip(&old_tasks).collect();
        let new_set: std::collections::HashSet<Option<u64>> = new_ids.iter().copied().collect();
        let changed = new_tasks
            .iter()
            .zip(&new_ids)
            .filter(|(task, id)| id.is_none() || old_by_id.get(*id) != Some(task))
            .map(|(task, _)| task.clone())
            .collect();
        let removed =
            old_ids.iter().flatten().filter(|o| !new_set.contains(&Some(**o))).map(|id| TaskId(*id)).collect();
        // The order of the tasks both have, and where the new ones go: unchanged when the old order without the gone
        // ones, with the new ones added at the end, is the new order.
        let kept: Vec<Option<u64>> = old_ids.iter().filter(|o| new_set.contains(o)).copied().collect();
        let appended: Vec<Option<u64>> = new_ids.iter().filter(|n| !old_by_id.contains_key(*n)).copied().collect();
        let order = (kept.iter().chain(&appended).copied().collect::<Vec<_>>() != new_ids)
            .then(|| new_ids.iter().flatten().map(|id| TaskId(*id)).collect());
        let mut set = serde_json::Map::new();
        for (key, value) in &new {
            if key != "rev" && old.get(key) != Some(value) {
                set.insert(key.clone(), value.clone());
            }
        }
        for key in old.keys() {
            if !new.contains_key(key) {
                set.insert(key.clone(), Value::Null);
            }
        }
        Self {
            rev: next.rev,
            base: base.rev,
            tasks: changed,
            removed,
            order,
            set,
            deleted: Vec::new(),
            whole: false,
            keep_older: false,
            older_tasks: Vec::new(),
        }
    }

    /// The overview this makes of `base` (the JSON of an overview with [`Self::base`] as its `rev`). Phones do the same,
    /// on the JSON they keep.
    pub fn apply(&self, base: &mut serde_json::Value) {
        use serde_json::Value;
        let Some(map) = base.as_object_mut() else { return };
        if self.whole {
            map.retain(|key, _| key == "tasks");
        }
        for (key, value) in &self.set {
            if value.is_null() {
                map.remove(key);
            } else {
                map.insert(key.clone(), value.clone());
            }
        }
        map.insert("rev".into(), self.rev.into());
        let mut tasks = match map.remove("tasks") {
            Some(Value::Array(tasks)) => tasks,
            _ => Vec::new(),
        };
        let id = |task: &Value| task.get("id").and_then(Value::as_u64);
        tasks.retain(|task| !self.removed.iter().any(|r| Some(r.0) == id(task)));
        for task in &self.tasks {
            match tasks.iter_mut().find(|t| id(t) == id(task)) {
                Some(old) => *old = task.clone(),
                None => tasks.push(task.clone()),
            }
        }
        if let Some(order) = &self.order {
            tasks.sort_by_key(|task| order.iter().position(|o| Some(o.0) == id(task)).unwrap_or(usize::MAX));
        }
        map.insert("tasks".into(), Value::Array(tasks));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// A new task in one repository of a project, alone: what an older computer can't do, as phones say.
    #[test]
    fn a_task_in_a_named_repository_needs_multi_repo() {
        let task = |extra: Value| -> Command {
            let mut command = serde_json::json!({ "type": "create_task", "project": "shop", "prompt": "Fix it" });
            command.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            serde_json::from_value(command).unwrap()
        };
        assert_eq!(task(serde_json::json!({})).feature(), None);
        assert_eq!(task(serde_json::json!({ "repo": "api" })).feature(), Some(feature::MULTI_REPO));
        assert_eq!(task(serde_json::json!({ "repos": ["web"] })).feature(), Some(feature::MULTI_REPO));
        let bases = serde_json::json!({ "repo": "api", "repos": ["web"], "bases": { "web": "release" } });
        assert_eq!(task(bases).feature(), Some(feature::REPO_BASES));
    }

    /// Several repositories cloned as one project, or a folder on the computer: what an older computer can't do.
    #[test]
    fn more_ways_to_add_a_project_need_project_sources() {
        let project = |json: Value| -> Command { serde_json::from_value(json).unwrap() };
        let clone = project(serde_json::json!({ "type": "create_project", "url": "https://github.com/acme/shop" }));
        assert_eq!(clone.feature(), Some(feature::CREATE_PROJECT));
        let group = project(serde_json::json!({ "type": "create_project", "urls": ["https://github.com/acme/api"] }));
        assert_eq!(group.feature(), Some(feature::PROJECT_SOURCES));
        let folder = project(serde_json::json!({ "type": "create_project", "path": "/Users/me/shop" }));
        assert_eq!(folder.feature(), Some(feature::PROJECT_SOURCES));
    }

    fn contract() -> Value {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mobile/contract/wire.json");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// 三端共用的样例：读进来再写出去，内容不变。
    #[test]
    fn contract_round_trips() {
        let contract = contract();
        for case in contract["phone"].as_array().unwrap() {
            let packet: Packet<PhoneMessage> = serde_json::from_value(case["json"].clone()).unwrap();
            assert_eq!(packet.v, VERSION);
            assert_eq!(serde_json::to_value(&packet).unwrap(), case["json"], "{}", case["name"]);
        }
        for case in contract["desktop"].as_array().unwrap() {
            let packet: Packet<DesktopMessage> = serde_json::from_value(case["json"].clone()).unwrap();
            assert_eq!(serde_json::to_value(&packet).unwrap(), case["json"], "{}", case["name"]);
        }
    }

    #[test]
    fn overview_patches_apply_as_phones_apply_them() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mobile/contract/behavior.json");
        let contract: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        for case in contract["overviewPatch"]["cases"].as_array().unwrap() {
            let patch: OverviewPatch = serde_json::from_value(case["patch"].clone()).unwrap();
            let mut overview = case["base"].clone();
            patch.apply(&mut overview);
            assert_eq!(overview, case["next"], "{}", case["name"]);
        }
    }

    #[test]
    fn a_patch_makes_the_newer_overview_of_the_older() {
        let contract = contract();
        let sample = contract["desktop"].as_array().unwrap().iter().find(|c| c["json"]["type"] == "overview").unwrap();
        let base: Overview = serde_json::from_value(sample["json"].clone()).unwrap();
        let mut next = base.clone();
        next.rev += 1;
        next.badge = Some(3);
        next.tasks.reverse();
        let mut gone = next.tasks.pop().unwrap();
        next.tasks[0].title = "Renamed".into();
        gone.id = TaskId(99);
        next.tasks.push(gone);
        next.theme = None;
        let patch = OverviewPatch::between(&base, &next);
        assert_eq!(patch.removed.len(), 1);
        assert_eq!(patch.tasks.len(), 2, "the renamed one and the new one");
        let mut applied = serde_json::to_value(&base).unwrap();
        patch.apply(&mut applied);
        assert_eq!(applied, serde_json::to_value(&next).unwrap());
        let unchanged = OverviewPatch::between(&next, &Overview { rev: next.rev + 1, ..next.clone() });
        assert!(unchanged.tasks.is_empty() && unchanged.removed.is_empty() && unchanged.set.is_empty());
        assert!(unchanged.order.is_none());
    }

    /// 列表状态的规则，手机端的测试读同一份样例。
    #[test]
    fn task_states_match_the_contract() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mobile/contract/behavior.json");
        let contract: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        for case in contract["rows"].as_array().unwrap() {
            let task = &case["task"];
            let review = task.get("review").map(|r| ReviewFacts {
                ok: r["ok"].as_bool().unwrap(),
                verdict: r["verdict"].as_str().unwrap(),
                finished_at: r["finishedAt"].as_u64().unwrap(),
            });
            let state = TaskState::of(
                task["status"].as_str().unwrap(),
                task.get("reviewingSince").is_some(),
                review,
                task["since"].as_u64().unwrap(),
            );
            assert_eq!(serde_json::to_value(state).unwrap(), case["state"], "{}", case["name"]);
            assert_eq!(serde_json::to_value(state.group()).unwrap(), case["group"], "{}", case["name"]);
        }
    }

    /// Which commands are decisions, from the list all three share.
    #[test]
    fn decisions_and_intents_match_the_contract() {
        let contract = contract();
        let list = |kind: &str| -> Vec<String> {
            contract["commands"][kind].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_string()).collect()
        };
        let (live, queued) = (list("live"), list("queued"));
        let mut seen = 0;
        for case in contract["phone"].as_array().unwrap() {
            let Some(command) = case["json"].get("command") else { continue };
            let kind = command["type"].as_str().unwrap();
            let command: Command = serde_json::from_value(command.clone()).unwrap();
            assert!(live.iter().chain(&queued).any(|k| k == kind), "{kind} is in neither list");
            assert_eq!(command.is_live(), live.iter().any(|k| k == kind), "{kind}");
            seen += 1;
        }
        assert!(seen > 20);
    }

    #[test]
    fn live_commands_expire_quickly() {
        let answer = Command::Answer { task: TaskId(1), option: 0, prompt: Some(3) };
        assert!(!answer.is_expired(1_000, 1_000 + LIVE_COMMAND_TTL_MS));
        assert!(answer.is_expired(1_000, 1_001 + LIVE_COMMAND_TTL_MS));
        let message = Command::SendMessage { task: TaskId(1), text: "hi".into(), images: Vec::new() };
        assert!(!message.is_expired(1_000, 1_001 + LIVE_COMMAND_TTL_MS));
        assert!(message.is_expired(0, COMMAND_TTL_MS + 1));
        assert!(!message.is_expired(5_000, 1_000), "手机的时钟快一点不算过期");
    }
}
