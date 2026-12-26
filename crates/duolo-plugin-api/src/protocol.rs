//! Messages between the host and a plugin program: JSON-RPC 2.0, one message per line on the program's
//! stdin and stdout (stderr goes to the plugin's log). See docs/plugin-p0.md, "Protocol".
//!
//! Third-party JS plugins share one runner process; there every message carries a `plugin` field that the
//! runner fills in, never the plugin's own code. A plugin with a process of its own leaves it out.
//! Field names are camelCase, like the phone protocol (`duolo_core::wire`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::capability::Capability;
use crate::{Command, TaskEvent, TaskId};

/// Method names.
pub mod method {
    // Host → plugin.
    pub const INITIALIZE: &str = "initialize";
    pub const INITIALIZED: &str = "initialized";
    pub const EVENT: &str = "event";
    pub const COMMAND_RUN: &str = "command/run";
    pub const HOOK_RUN: &str = "hook/run";
    pub const SCHEDULE_FIRE: &str = "schedule/fire";
    /// An agent uses one of the plugin's `agent_tools` ([`super::ToolCallParams`]).
    pub const TOOL_CALL: &str = "tool/call";
    /// Duolo Bot uses one of the plugin's `bot_tools` ([`super::BotToolRunParams`]).
    pub const BOT_TOOL_RUN: &str = "botTool/run";
    pub const LOCALE_CHANGED: &str = "locale/changed";
    pub const SHUTDOWN: &str = "shutdown";
    // Plugin → host.
    pub const OVERVIEW: &str = "overview";
    pub const EVENTS_SINCE: &str = "events/since";
    pub const EXECUTE: &str = "execute";
    pub const STORAGE_GET: &str = "storage/get";
    pub const STORAGE_SET: &str = "storage/set";
    pub const STORAGE_DELETE: &str = "storage/delete";
    pub const STORAGE_KEYS: &str = "storage/keys";
    pub const NOTIFY: &str = "notify";
    pub const LOG: &str = "log";
    pub const TERMINAL_OPEN: &str = "terminal/open";
    pub const TERMINAL_WRITE: &str = "terminal/write";
    pub const ACTION_STATE: &str = "taskActions/setState";
    pub const TASK_NOTICE: &str = "notify/task";
    pub const BADGE: &str = "badge/set";
    pub const AGENT_ASK: &str = "agent/ask";
    // A task's code, review and shells: what the built-in panels use (docs/builtin-plugins.md, step 4).
    pub const GIT_CHANGES: &str = "git/changes";
    pub const GIT_FILE_DIFF: &str = "git/fileDiff";
    pub const COMMENTS_SEND: &str = "comments/send";
    pub const REVIEW_START: &str = "review/start";
    pub const REVIEW_CANCEL: &str = "review/cancel";
    pub const REVIEW_DECIDE: &str = "review/decide";
    pub const SHELL_OPEN: &str = "shell/open";
    pub const SHELL_CLOSE: &str = "shell/close";
    /// Every account's quota as Duolo last read it (`Vec<UsageAccount>`); quota events say when it changes.
    pub const USAGE_ACCOUNTS: &str = "usage/accounts";
    /// What the user wrote in a plugin's panel, to an agent of the task, as if typed (prompt hooks apply).
    pub const MESSAGE_SEND: &str = "message/send";
    /// Which tasks may use which of the plugin's resources ([`super::ProjectGrants`]); the plugin's own only.
    pub const GRANTS_GET: &str = "grants/get";
    pub const GRANTS_SET: &str = "grants/set";
    /// A task follows the project's default for a resource again.
    pub const GRANTS_INHERIT: &str = "grants/inherit";
    /// Passwords in the system's credential store, apart from other plugins'.
    pub const SECRETS_GET: &str = "secrets/get";
    pub const SECRETS_SET: &str = "secrets/set";
    pub const SECRETS_DELETE: &str = "secrets/delete";
    /// The projects in Duolo's saved state, as `{"projects": [{"id": …}]}`, for built-in plugins: to drop what they
    /// keep for projects that are gone.
    pub const LEGACY_STATE: &str = "legacy/state";
    /// A password Duolo kept before a built-in plugin took it over, under one of Duolo's own services in the
    /// system's credential store: read it, or delete it (`LegacySecretParams`).
    pub const LEGACY_SECRET: &str = "legacy/secret";
    /// Opens a web page in the user's browser; from the plugin's window only (a click there), never its program.
    pub const URL_OPEN: &str = "url/open";
    /// The task methods above, which the host hands to the desktop app as they are.
    pub const TASK_CALLS: &[&str] = &[
        GIT_CHANGES,
        GIT_FILE_DIFF,
        COMMENTS_SEND,
        REVIEW_START,
        REVIEW_CANCEL,
        REVIEW_DECIDE,
        SHELL_OPEN,
        SHELL_CLOSE,
        MESSAGE_SEND,
    ];
}

/// Largest message, either way.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
/// Requests a plugin may have waiting for an answer at once.
pub const MAX_PENDING: usize = 16;
/// Size of a plugin's key-value store.
pub const STORAGE_LIMIT_BYTES: usize = 5 * 1024 * 1024;
/// Events per `event` notification (the same page size as the phone).
pub const EVENT_PAGE: usize = 200;
/// Events queued per plugin; when full the oldest are dropped and the next batch says how many.
pub const EVENT_QUEUE: usize = 1000;
/// Time one plugin gets to answer a hook, and the whole chain of plugins on one hook.
pub const HOOK_TIMEOUT_MS: u64 = 1000;
pub const HOOK_CHAIN_TIMEOUT_MS: u64 = 2000;

/// `initialize` (host → plugin), the first message.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    /// [`crate::API_VERSION`].
    pub api: (u32, u32),
    pub duolo: String,
    pub plugin: String,
    /// The user's language, e.g. `zh-CN`.
    pub locale: String,
    /// What the user granted; calls that need anything else are refused.
    #[cfg_attr(feature = "schema", schemars(with = "Vec<String>"))]
    pub capabilities: Vec<Capability>,
    /// A folder the plugin may keep files in.
    pub data_dir: String,
}

/// The answer to `initialize`: what the plugin handles. Anything it leaves out is not sent to it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InitializeResult {
    pub commands: Vec<String>,
    pub hooks: Vec<String>,
    /// Event types (`status`, `message`, …, as in [`crate::EventKind`]) it wants.
    pub events: Vec<String>,
}

/// Events about quota windows contain only normalized usage and a process-local account handle.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaKind {
    QuotaChanged,
    QuotaWarning,
    QuotaLimit,
    QuotaReset,
}

impl QuotaKind {
    pub const ALL: [Self; 4] = [Self::QuotaChanged, Self::QuotaWarning, Self::QuotaLimit, Self::QuotaReset];

    pub fn name(self) -> &'static str {
        match self {
            Self::QuotaChanged => "quota_changed",
            Self::QuotaWarning => "quota_warning",
            Self::QuotaLimit => "quota_limit",
            Self::QuotaReset => "quota_reset",
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaEvent {
    #[serde(rename = "type")]
    pub kind: QuotaKind,
    pub at: u64,
    pub agent: String,
    pub account: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PluginEvent {
    Task(TaskEvent),
    Quota(QuotaEvent),
    States(TaskStates),
}

/// `task_states` event: every task's state as the task list shows it, sent each time Duolo looks (several
/// times a second). Only the latest one waits in a plugin's queue. This is what reminder rules watch.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStates {
    #[serde(rename = "type")]
    pub kind: TaskStatesKind,
    /// Milliseconds since the Unix epoch.
    pub at: u64,
    pub tasks: Vec<TaskStateEntry>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskStatesKind {
    #[serde(rename = "task_states")]
    TaskStates,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStateEntry {
    pub task: TaskId,
    pub state: duolo_core::wire::TaskState,
    /// Created by an automation (its results go to the dispatch bot rather than to the user).
    #[serde(default)]
    pub automation: bool,
    /// Everything the task waits on the user for, one key per thing: `prompt-<event>` (a choice to make),
    /// `plan-<id>` and `ask-<at>` (Duolo Bot's plan and question), `review-<round>-<item>` (a declined finding to
    /// decide on). A new key is a new thing to remind of even while the state stays the same. Empty when nothing waits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<String>,
}

/// `notify/task` (plugin → host): remind the user of a task. Duolo picks the channels (a system notification
/// unless the user is looking at the task, a push to the phone, a sound) and the user's settings apply.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskNoticeParams {
    pub task: TaskId,
    pub kind: NoticeKind,
    /// The state that prompted it.
    pub state: duolo_core::wire::TaskState,
    /// The `waiting` keys that are new and prompted it; empty for a plain state change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeKind {
    /// Waiting for the user, or something broke.
    NeedsYou,
    /// Finished writing or reviewing.
    Done,
}

/// `badge/set` (plugin → host): the number on Duolo's icon (the Dock, the taskbar). Cleared when the plugin
/// stops.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BadgeParams {
    pub count: u32,
}

/// One account's quota, for plugins that draw it (`usage/accounts`). Duolo reads it from the agent's own
/// login; plugins never see credentials or who the account belongs to: `account` is a number that stays the
/// same while Duolo runs, the same as in quota events.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageAccount {
    /// The agent kind (`claude`, `codex`).
    pub agent: String,
    pub account: u64,
    /// The plan (`Max 20x`, `Pro`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Shortest window first; empty until read.
    pub windows: Vec<UsageWindowInfo>,
    /// When it was read (Unix seconds); `None` until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<u64>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindowInfo {
    pub minutes: u32,
    /// 0–100.
    pub percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
    /// A window for one model only (`Opus`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// `git/changes` (plugin → host): a task's changes against where it started, as the changes panel lists them
/// (`{ from, to, files }`). `review/cancel` and `shell/open` take the same parameters.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskParams {
    pub task: TaskId,
}

/// `git/fileDiff` (plugin → host): one file's diff; `from` and `to` are what `git/changes` answered.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffParams {
    pub task: TaskId,
    pub from: String,
    pub to: String,
    pub path: String,
    #[serde(default)]
    pub old_path: Option<String>,
}

/// `comments/send` (plugin → host): comments on the diff, sent to the task's writer as one message.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentsParams {
    pub task: TaskId,
    pub comments: Vec<LineComment>,
}

/// A comment on lines of a file in the diff.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineComment {
    pub path: String,
    pub start: u32,
    pub end: u32,
    /// On deleted lines: the line numbers are the old file's.
    #[serde(default)]
    pub old: bool,
    #[serde(default)]
    pub code: String,
    pub body: String,
}

/// `review/start` (plugin → host): review the task, with `reviewer` (an agent kind) or the usual one.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewStartParams {
    pub task: TaskId,
    #[serde(default)]
    pub reviewer: Option<String>,
}

/// `review/decide` (plugin → host): the user's decision on a review finding; `mustFix` sends it to the writer.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDecideParams {
    pub task: TaskId,
    pub item: u32,
    pub decision: FindingDecision,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingDecision {
    Accepted,
    MustFix,
}

/// `message/send` (plugin → host): text to one agent of a task.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageParams {
    pub task: TaskId,
    pub agent: u32,
    pub text: String,
}

/// `shell/close` (plugin → host): close one of the task's shells.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCloseParams {
    pub task: TaskId,
    pub agent: u32,
}

/// What a task source (`task_sources` in a manifest, e.g. GitHub issues) answers to. Duolo runs its commands
/// with `command/run`: [`task_source::LIST`] with the arguments `[repo, search, mine]` (`mine` is `"true"` or
/// `"false"`) answers `Vec<SourceItem>`; [`task_source::FETCH`] with `[repo, input, note]` answers
/// [`SourceDraft`]. `repo` is the folder of the task's repository; `input` what the user typed (a number,
/// `#123` or a link); `note` the user's own words, to put after the item.
pub mod task_source {
    pub const LIST: &str = "list";
    pub const FETCH: &str = "fetch";
}

/// One item of a task source's list.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceItem {
    pub number: u64,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub updated_at: String,
}

/// An item turned into a new task's request.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceDraft {
    pub number: u64,
    pub url: String,
    pub title: String,
    /// The request: the item's content, then the user's note.
    pub prompt: String,
}

/// `url/open` (plugin window → host): the page to open, `https://` only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UrlOpenParams {
    pub url: String,
}

/// `agent/ask` (plugin → host): a one-off question to the user's quick AI agent (the one Duolo uses for small
/// jobs), without a task. Takes seconds; uses the user's quota.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAskParams {
    pub prompt: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAskResult {
    pub text: String,
}

/// `event` (host → plugin, notification): observed task or quota events.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventParams {
    pub events: Vec<PluginEvent>,
    /// Events dropped since the last batch because the plugin's queue was full.
    #[serde(default)]
    pub dropped: u64,
}

/// `command/run` (host → plugin): the user ran one of its commands (⌘K, a toolbar button,
/// `duolo <plugin> <command>`).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandRunParams {
    pub command: String,
    /// The task whose toolbar the button was on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<u32>,
    #[serde(default)]
    pub args: Vec<String>,
}

/// `tool/call` (host → plugin): an agent of `task` uses one of the plugin's `agent_tools`. The host has
/// checked that the call comes from that task's agent; whether the call is allowed is for the plugin to say
/// from `grants`. Answers with what the agent gets back (any JSON).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallParams {
    pub tool: String,
    pub task: TaskId,
    /// Resource id → level, for the resources this task may use (its own setting, or else the project's).
    #[serde(default)]
    pub grants: BTreeMap<String, String>,
    #[serde(default)]
    pub arguments: Value,
}

/// `botTool/run` (host → plugin): Duolo Bot uses one of the plugin's `bot_tools`, directly or from a plan the
/// user approved (Duolo checked the approval). Answers with one sentence for the bot and the plan card (a string,
/// or `{ "note": "…" }`); a thrown error's message is shown as the reason it failed.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotToolRunParams {
    pub tool: String,
    /// What the bot passed, a JSON object.
    #[serde(default)]
    pub params: Value,
}

/// `grants/get`: a project's grants of the calling plugin's resources.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantsGetParams {
    pub project: String,
}

/// The answer to `grants/get`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectGrants {
    /// Resource id → level the project's tasks get unless set on the task.
    pub defaults: BTreeMap<String, String>,
    /// Tasks with a setting of their own.
    pub tasks: Vec<TaskGrants>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskGrants {
    pub task: TaskId,
    /// Resource id → level; `null` means set to "may not use" on this task.
    pub grants: BTreeMap<String, Option<String>>,
}

/// `grants/set`: without `task`, the project's default (`level: null` removes it); with `task`, that task's
/// own setting (`level: null` means it may not use the resource). Levels are those in the manifest's `grants`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantSetParams {
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    pub resource: String,
    #[serde(default)]
    pub level: Option<String>,
}

/// `grants/inherit`: the task follows the project's default for `resource` again.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantInheritParams {
    pub task: TaskId,
    pub resource: String,
}

/// `secrets/set`. `secrets/get` and `secrets/delete` take a [`StorageKey`]; `secrets/get` answers [`SecretValue`].
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretSetParams {
    pub key: String,
    pub value: String,
}

/// `legacy/secret`: the entry `key` of `service` (an `io.duolo.*` service), read, or deleted when `delete`.
/// Answers [`SecretValue`] (`null` after deleting). Built-in plugins only, so not part of the SDK.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacySecretParams {
    pub service: String,
    pub key: String,
    #[serde(default)]
    pub delete: bool,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretValue {
    /// `null` when nothing is saved under the key.
    pub value: Option<String>,
}

/// The transform hooks of P0. There are no blocking hooks yet.
pub mod hook {
    /// Payload [`super::TaskCreateBefore`]: may change the request, title and branch of a new task.
    pub const TASK_CREATE_BEFORE: &str = "task.create.before";
    /// Payload [`super::AgentPromptBefore`]: may change what is sent to an agent.
    pub const AGENT_PROMPT_BEFORE: &str = "agent.prompt.before";
    pub const ALL: &[&str] = &[TASK_CREATE_BEFORE, AGENT_PROMPT_BEFORE];

    /// What a plugin must be granted to take part in `hook`.
    pub fn capability(hook: &str) -> crate::Capability {
        if hook == AGENT_PROMPT_BEFORE {
            crate::Capability::HooksPrompt
        } else {
            crate::Capability::HooksTransform
        }
    }
}

/// `hook/run` (host → plugin).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookRunParams {
    pub hook: String,
    pub payload: Value,
}

/// The answer to `hook/run`: go on with this payload (changed or not).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "camelCase")]
pub enum HookDecision {
    Continue { payload: Value },
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCreateBefore {
    pub project: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPromptBefore {
    pub task: TaskId,
    pub agent: u32,
    pub text: String,
}

/// `schedule/fire` (host → plugin): a schedule from the manifest is due. `run` numbers the wake-ups,
/// so a plugin can tell a repeat from a new one.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleFireParams {
    pub schedule: String,
    pub run: u64,
}

/// `locale/changed` (host → plugin, notification).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocaleChangedParams {
    pub locale: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalOpenParams {
    pub task: TaskId,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalWriteParams {
    pub task: TaskId,
    pub terminal: u32,
    pub text: String,
}

/// `events/since` (plugin → host): a task's events after number `after`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsSinceParams {
    pub task: TaskId,
    pub after: u64,
}

/// `execute` (plugin → host): run a command. `id` makes it idempotent: a repeat with the same id is
/// not run twice (the same rule as commands from the phone).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecuteParams {
    pub id: String,
    pub command: Command,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageKey {
    pub key: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageSetParams {
    pub key: String,
    pub value: Value,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageValue {
    /// `null` when the key is not set.
    pub value: Value,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageKeys {
    pub keys: Vec<String>,
}

/// `notify` (plugin → host): a system notification; clicking it opens `task` when given.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyParams {
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// `log` (plugin → host, notification): a line in the plugin's log.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogParams {
    pub level: LogLevel,
    pub message: String,
}

/// `taskActions/setState` (plugin → host): the badge and busy state of one of its toolbar buttons on a task.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionStateParams {
    pub task: TaskId,
    pub action: String,
    /// A short text in the corner of the button (`3`); `null` removes it.
    #[serde(default)]
    pub badge: Option<String>,
    #[serde(default)]
    pub busy: bool,
}

/// Error codes in `error.data.code` of an answer. Like `UserError` codes, they carry no sentences; the SDK
/// shows them in the user's language.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    CapabilityDenied,
    UnknownMethod,
    InvalidParams,
    TooLarge,
    Busy,
    /// The command ran and failed; the message carries its `UserError` code.
    CommandFailed,
}

/// The capability a plugin needs to call a host method; `None` means anyone may. Unknown methods are not
/// in here and get [`ErrorCode::UnknownMethod`].
pub fn method_capability(name: &str) -> Option<Option<Capability>> {
    use method::*;
    Some(match name {
        OVERVIEW | EVENTS_SINCE => Some(Capability::TaskRead),
        STORAGE_GET | STORAGE_SET | STORAGE_DELETE | STORAGE_KEYS => Some(Capability::StorageOwn),
        NOTIFY | TASK_NOTICE | BADGE => Some(Capability::Notify),
        AGENT_ASK => Some(Capability::AgentAsk),
        USAGE_ACCOUNTS => Some(Capability::UsageRead),
        GIT_CHANGES | GIT_FILE_DIFF => Some(Capability::GitRead),
        // Sending to the agent on the user's behalf: high risk.
        COMMENTS_SEND | REVIEW_DECIDE | MESSAGE_SEND => Some(Capability::AgentSend),
        REVIEW_START | REVIEW_CANCEL => Some(Capability::TaskWrite),
        SHELL_OPEN | SHELL_CLOSE => Some(Capability::TerminalOpen),
        GRANTS_GET | GRANTS_SET | GRANTS_INHERIT => Some(Capability::GrantsOwn),
        SECRETS_GET | SECRETS_SET | SECRETS_DELETE => Some(Capability::SecretsOwn),
        URL_OPEN => Some(Capability::UrlOpen),
        // Built-in plugins only (checked by the gate).
        LEGACY_STATE | LEGACY_SECRET => None,
        TERMINAL_OPEN | TERMINAL_WRITE => Some(Capability::TerminalOpen),
        ACTION_STATE => Some(Capability::UiActions),
        // Checked per command, see `command_capability`.
        EXECUTE | LOG => None,
        _ => return None,
    })
}

/// The capability a plugin needs to run a command through `execute`; `None` means plugins may not run it.
/// Answering an agent's question, pressing keys on its screen and approving plans decide for the user, so
/// no plugin gets them in P0 (docs/plugin-p0.md, "duolo-plugin-api").
pub fn command_capability(command: &Command) -> Option<Capability> {
    match command {
        // Which of the user's accounts a task uses is the user's to decide.
        Command::CreateTask { account: Some(_), .. } => None,
        Command::CreateTask { .. } => Some(Capability::TaskCreate),
        // Adding a project gives agents a folder: the user's to decide.
        Command::CreateProject { .. } => None,
        Command::StartReview { .. }
        | Command::SwitchWriter { .. }
        | Command::ResumeSession { .. }
        | Command::SetReviewer { .. }
        | Command::ReviewWith { .. }
        | Command::CancelReview { .. }
        | Command::CloseTask { .. } => Some(Capability::TaskWrite),
        Command::SendMessage { .. } | Command::Interrupt { .. } | Command::SendFindings { .. } => {
            Some(Capability::AgentSend)
        }
        Command::Answer { .. }
        | Command::AnswerForm { .. }
        | Command::PressKeys { .. }
        | Command::ApprovePlan { .. }
        | Command::DiscardPlan { .. }
        | Command::CancelWake { .. }
        | Command::DecideFinding { .. }
        | Command::OpenBot
        | Command::NewBotConversation
        | Command::SetAutomationEnabled { .. }
        | Command::RunAutomation { .. }
        // Phones' own: stopping the writer, forking, and the user's subscriptions are for the user to decide.
        | Command::Handoff { .. }
        | Command::ChangeAccount { .. }
        | Command::DecideFindingSeen { .. }
        | Command::FindingsLooked { .. }
        | Command::ChooseAccount { .. }
        | Command::SetAutoSwitchAccount { .. }
        | Command::SetTaskAccount { .. }
        | Command::RestartAgent { .. }
        | Command::SetSurface { .. }
        | Command::WithdrawMessage { .. }
        | Command::SendMessageNow { .. }
        | Command::CreatePr { .. }
        | Command::MergeTask { .. }
        | Command::ResetUsageLimit { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unknown fields are ignored, so a newer SDK adding an optional field still works with this host.
    #[test]
    fn terminal_params_accept_fields_from_newer_plugins() {
        let open: TerminalOpenParams = serde_json::from_str(r#"{"task": 3, "title": "Logs"}"#).unwrap();
        assert_eq!(open.task, TaskId(3));
        let write: Result<TerminalWriteParams, _> =
            serde_json::from_str(r#"{"task": 3, "terminal": 1, "text": "ls", "newer": true}"#);
        assert!(write.is_ok(), "{write:?}");
    }

    /// Every sample in `fixtures/protocol.json` reads into its type and writes back unchanged, so the SDK
    /// (which is generated from the same samples' shapes) and the host agree on the wire format.
    #[test]
    fn samples_round_trip() {
        fn check<T: serde::de::DeserializeOwned + Serialize>(sample: &Value) {
            let typed: T = serde_json::from_value(sample.clone()).unwrap_or_else(|e| panic!("{sample}: {e}"));
            assert_eq!(&serde_json::to_value(typed).unwrap(), sample);
        }
        let samples: Value = serde_json::from_str(include_str!("../fixtures/protocol.json")).unwrap();
        let samples = samples.as_object().unwrap();
        for (name, sample) in samples {
            match name.as_str() {
                "initialize" => check::<InitializeParams>(sample),
                "initializeResult" => check::<InitializeResult>(sample),
                "event" => check::<EventParams>(sample),
                "commandRun" => check::<CommandRunParams>(sample),
                "hookRun" => check::<HookRunParams>(sample),
                "hookDecision" => check::<HookDecision>(sample),
                "taskCreateBefore" => check::<TaskCreateBefore>(sample),
                "agentPromptBefore" => check::<AgentPromptBefore>(sample),
                "scheduleFire" => check::<ScheduleFireParams>(sample),
                "localeChanged" => check::<LocaleChangedParams>(sample),
                "eventsSince" => check::<EventsSinceParams>(sample),
                "terminalOpen" => check::<TerminalOpenParams>(sample),
                "terminalWrite" => check::<TerminalWriteParams>(sample),
                "execute" => check::<ExecuteParams>(sample),
                "storageGet" => check::<StorageKey>(sample),
                "storageSet" => check::<StorageSetParams>(sample),
                "storageValue" => check::<StorageValue>(sample),
                "storageKeys" => check::<StorageKeys>(sample),
                "notify" => check::<NotifyParams>(sample),
                "log" => check::<LogParams>(sample),
                "actionState" => check::<ActionStateParams>(sample),
                "errorCode" => check::<ErrorCode>(sample),
                "toolCall" => check::<ToolCallParams>(sample),
                "botToolRun" => check::<BotToolRunParams>(sample),
                "grantsGet" => check::<GrantsGetParams>(sample),
                "projectGrants" => check::<ProjectGrants>(sample),
                "grantSet" => check::<GrantSetParams>(sample),
                "grantInherit" => check::<GrantInheritParams>(sample),
                "secretSet" => check::<SecretSetParams>(sample),
                "secretValue" => check::<SecretValue>(sample),
                other => panic!("no type for sample {other}"),
            }
        }
        assert_eq!(samples.len(), 30);
    }

    #[test]
    fn host_methods_need_capabilities() {
        assert_eq!(method_capability(method::OVERVIEW), Some(Some(Capability::TaskRead)));
        assert_eq!(method_capability(method::LOG), Some(None));
        assert_eq!(method_capability("terminal/send"), None);
    }

    #[test]
    fn plugins_cannot_decide_for_the_user() {
        let task = TaskId(1);
        assert_eq!(
            command_capability(&Command::SendMessage { task, text: "hi".into(), images: Vec::new() }),
            Some(Capability::AgentSend)
        );
        assert_eq!(command_capability(&Command::CloseTask { task }), Some(Capability::TaskWrite));
        assert_eq!(command_capability(&Command::Answer { task, option: 0, prompt: None }), None);
        assert_eq!(command_capability(&Command::ApprovePlan { plan: 1, items: None }), None);
    }
}
