//! 发给界面的数据。界面只读这些结构，不直接接触领域模型，以后手机端和网页端沿用同一份格式。

use duolo_core::wire::{ReviewFacts, TaskState};
use std::collections::BTreeMap;

use duolo_core::{
    AgentRole, Automation, Decision, Finding, IssueRef, Paths, Permission, Review, RunOutcome, RunTrigger, Settings,
    Severity, State, Surface, Task,
};
use duolo_engine::{AgentStatus, Check, CheckKind, DiffStat, Draft, Engine, Plugin};
use duolo_plugin_api::protocol::SourceDraft;
use serde::{Deserialize, Serialize};

/// 侧边栏和首页需要的全部状态。后台定时生成，内容变化时推送给界面。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub projects: Vec<ProjectView>,
    /// 项目按你最近动过的排（设置里选的）；否则按拖好的顺序，侧边栏可以拖动。
    pub projects_by_recent: bool,
    /// 所有定时任务（"定时任务"页面），按建的先后。
    pub automations: Vec<AutomationView>,
    /// 专门放"不针对哪个项目"的定时任务的项目，界面把它的定时任务显示为"不指定项目"。
    pub automations_project: Option<String>,
    /// The project of quick tasks (made on first use): the UI names it and lists it after the others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scratch_project: Option<String>,
    /// 调度 bot 的任务（还没打开过调度时为 null）和它所在的项目：这个项目不在侧边栏的项目列表里，bot 置顶。
    pub bot: Option<u64>,
    pub bot_project: Option<String>,
    /// The dispatch bot is on (Settings → General): the sidebar shows its row.
    pub dispatch: bool,
    /// bot 拆出来的方案，按提出的先后。
    pub plans: Vec<PlanView>,
    /// The bot asks you to pick one of a few options (it waits for you in its panel).
    pub bot_ask: Option<BotAskView>,
    pub running: usize,
    pub needs_input: usize,
}

/// A session to resume (`session_history`).
#[derive(Debug, Serialize)]
pub struct SessionView {
    pub id: String,
    pub title: String,
    /// Unix seconds.
    pub updated: u64,
    pub created: u64,
    /// The user never said anything in it.
    pub empty: bool,
    /// The file it is kept in.
    pub log: Option<String>,
    /// The agent's kind.
    pub kind: String,
    /// The folder it works in.
    pub folder: String,
    /// The project that folder is in; None: resuming adds one.
    pub project: Option<String>,
    /// The folder inside that project's root; empty at the root or in no project. The whole path in a worktree of the
    /// project's repository that is elsewhere.
    pub inside: String,
    /// The nested repository it works in.
    pub repo: Option<String>,
    /// The task already resuming it.
    pub task: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct SessionHistoryView {
    /// Newest first.
    pub sessions: Vec<SessionView>,
    /// Only the newest were read: there are more.
    pub more: bool,
}

/// What can be moved over from Orca (`orca_scan`).
#[derive(Debug, Serialize)]
pub struct OrcaScanView {
    pub projects: Vec<OrcaProjectView>,
    /// How many of its projects are on other computers, which are left out.
    pub remote: usize,
    /// Agents with accounts signed in to in Orca: the name and how many.
    pub accounts: Vec<(String, usize)>,
    /// An agent goes on with the account Orca uses: something to do without any project.
    pub switches: bool,
    /// Agents whose sessions could not be read, by name.
    pub failed: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct OrcaProjectView {
    pub path: String,
    /// The folder it is, or would be, a project of.
    pub root: String,
    pub name: String,
    /// The Duolo project it already is.
    pub project: Option<String>,
    /// Why it can't be added.
    pub problem: Option<crate::error::Error>,
    /// The branch new tasks start from and the command they run first, as set in Orca.
    pub base: Option<String>,
    pub setup: Option<String>,
    /// The setup command that isn't taken over: Orca asks first or skips it, or it only works there.
    pub setup_left: Option<String>,
    /// The last session in each of its checkouts, newest first.
    pub sessions: Vec<OrcaSessionView>,
}

#[derive(Debug, Serialize)]
pub struct OrcaSessionView {
    pub id: String,
    pub title: String,
    /// Unix seconds.
    pub updated: u64,
    /// The agent's kind.
    pub kind: String,
    pub folder: String,
    /// The task already resuming it.
    pub task: Option<u64>,
}

/// A project chosen to be added (`orca_import`), with the folder and the setup command the user was shown.
#[derive(Debug, Serialize, Deserialize)]
pub struct OrcaProjectArg {
    pub path: String,
    pub root: String,
    pub setup: Option<String>,
}

/// A session chosen to be moved over (`orca_import`).
#[derive(Debug, Serialize, Deserialize)]
pub struct OrcaPickArg {
    /// The folder (`root`) of the project it was listed in.
    pub project: String,
    pub folder: String,
    pub kind: String,
    pub session: String,
}

/// What was moved over (`orca_import`).
#[derive(Debug, Serialize)]
pub struct OrcaImportedView {
    pub projects: usize,
    pub tasks: usize,
    /// What could not be, by its folder, and why.
    pub failed: Vec<(String, crate::error::Error)>,
}

/// One turn of a session's conversation (`session_preview`).
#[derive(Debug, Serialize)]
pub struct TurnView {
    /// Said by the user; otherwise by the agent.
    pub user: bool,
    pub text: String,
}

/// Starting at login and staying awake (Settings → General).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundSettingsView {
    pub launch_at_login: bool,
    /// Asked once, after the first phone paired, whether to start at login.
    pub login_asked: bool,
    pub keep_awake: bool,
}

/// Sharing usage statistics (Settings → General, the first run).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSharingView {
    pub on: bool,
    /// False when nothing is ever sent from here (`crate::stats::available`): there is nothing to choose.
    pub available: bool,
}

/// A decision that can only be presented by a visible desktop window.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DesktopPrompt {
    Login,
    Plugin { plugin: Box<PluginInfoView>, node: Option<duolo_plugin_host::NodeInfo> },
}

/// What quitting does (Settings → General), and what keeps working only while Duolo runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuitOptionsView {
    /// `null`: ask.
    pub remembered: Option<duolo_core::OnQuit>,
    pub live: usize,
    /// How many of those go on when Duolo quits without stopping them.
    pub kept: usize,
    /// Agents in terminals can go on without Duolo on this computer.
    pub keeps: bool,
    /// Paired phones: they lose this computer when Duolo quits.
    pub phones: usize,
    /// Automations that are on: they only run while Duolo runs.
    pub automations: usize,
}

impl QuitOptionsView {
    /// Apply the saved choice identically to a window or tray full quit.
    pub fn confirm_full_quit(&self) -> bool {
        self.live > 0 && !matches!(self.remembered, Some(duolo_core::OnQuit::Leave | duolo_core::OnQuit::Stop))
    }

    pub fn needs_dialog(&self) -> bool {
        self.remembered.is_none() && (self.live > 0 || self.phones > 0 || self.automations > 0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectView {
    pub id: String,
    pub name: String,
    pub root: String,
    /// 新任务的初始化命令；没设时为 None。
    pub setup: Option<String>,
    pub tasks: Vec<TaskView>,
}

/// 定时任务。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationView {
    pub id: u64,
    pub name: String,
    /// 在哪个项目。
    pub project: String,
    /// 发进这个任务接着对话；为 None 时每次在项目里新建任务。
    pub task: Option<u64>,
    pub prompt: String,
    /// 写代码的 Agent（插件 id）；用默认的时为 None。
    pub agent: Option<String>,
    pub base: Option<String>,
    pub cron: String,
    /// The account its tasks' writers use ([`AccountView::id`]); None: the one chosen for the agent.
    pub account: Option<String>,
    pub enabled: bool,
    /// 连续失败好几次被自动暂停的。
    pub auto_paused: bool,
    /// 下一次（Unix 秒）。
    pub next_run_at: Option<u64>,
    /// 已经要求立即运行、还没执行。
    pub run_requested: bool,
    /// 最近的执行，新的在前。
    pub runs: Vec<RunView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunView {
    pub scheduled_for: u64,
    pub at: u64,
    pub manual: bool,
    /// `starting`、`started`、`skipped` 或 `failed`。
    pub outcome: &'static str,
    /// 建的任务（`started`）。
    pub task: Option<u64>,
    /// 跳过的原因（`automation.skip.<code>`）或失败的错误码（`error.<code>`）。
    pub code: Option<String>,
    /// 失败时填进错误文案的参数。
    pub params: std::collections::BTreeMap<String, String>,
    /// 建的任务停下来后的结果（Agent 报告的，或 Duolo 按状态记的）。
    pub result: Option<duolo_core::RunResult>,
    /// Started a task but will get no result: the task was closed first, or a later run went into it.
    pub stopped: bool,
}

/// One of a multi-repo task's checkouts, for the UI (see `Task::checkouts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutView {
    pub name: String,
    pub branch: String,
    pub base: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    pub id: u64,
    pub title: String,
    pub prompt: String,
    /// 还没有需求、也没改过名的空白任务，界面按当前语言显示为"新任务"。
    pub untitled: bool,
    pub branch: String,
    pub base: String,
    pub worktree: String,
    pub created_at: u64,
    pub agents: Vec<AgentView>,
    /// 审阅用的 Agent。
    pub reviewer: ReviewerView,
    pub can_self_review: bool,
    /// 改的是项目里的哪个仓库（相对项目文件夹的路径）；项目本身就是仓库时为空。
    pub repo: String,
    /// A multi-repo task's checkouts, the main one first: each folder's name in the task's folder, branch and base.
    /// Empty for a task of one repository.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checkouts: Vec<CheckoutView>,
    /// 正在后台审阅时的开始时间（Unix 秒）。
    pub reviewing_since: Option<u64>,
    /// Whether the running review only reads; None before that is known, and when none runs.
    pub reviewing_read_only: Option<bool>,
    /// The base branch the running review compares with; the task's base may have changed since it started.
    pub reviewing_base: Option<String>,
    /// What the running review's reviewer did lately (what it said, the files it read), oldest first.
    pub review_progress: Vec<String>,
    pub review_preview: Vec<FindingView>,
    pub review: Option<ReviewView>,
    /// 之前几轮的审阅，新的在前。
    pub earlier_reviews: Vec<ReviewView>,
    /// 列表上显示的状态（写代码的 Agent 和审阅合在一起），和手机端同一套规则。
    pub state: TaskState,
    /// 换回来时能接着原来会话的 Agent（插件 id）。
    pub resumable: Vec<String>,
    /// 从哪个任务分出来的。
    pub forked_from: Option<u64>,
    /// 由哪个定时任务自动建的。
    pub automation: Option<u64>,
    /// 从哪个 GitHub issue 建的。
    pub issue: Option<IssueView>,
    /// 这个任务自己选的权限；没选过时为 null，按设置（界面按 [`LaunchSettingsView`] 算出来）。
    pub permission: Option<Permission>,
    /// 直接在项目文件夹里运行（没有用 git）：没有分支，看改动、审阅、合并、分出新任务都用不了。
    pub in_place: bool,
    /// It works right on a branch that was there before it, see `Task::existing_branch`.
    pub existing_branch: bool,
    /// How many resources of each plugin the task may use (plugin id → count), for the toolbar's `task.grants`.
    pub grants: BTreeMap<String, usize>,
    /// 最近一次记下的改动统计（事件摘要里的，不现跑 git）；还没改过时为 null。侧边栏每行的第二行用。
    pub diff: Option<DiffView>,
    /// 调度 bot 按哪份方案建的。
    pub plan: Option<u64>,
    /// 最后一句对话（事件摘要里的）。调度 bot 那一行的第二行用。
    pub last: String,
    /// 在等你选的提示（列表状态是"等你"时才有）：和 bot 的对话里直接回答。
    pub waiting: Option<WaitingView>,
    /// The writer is a session started fresh when its account ran out with a large context: said at the top of the
    /// task, with a way back to the earlier session, until the user speaks in the new one.
    pub fresh_session: Option<FreshSessionView>,
    /// How its agent fares with its accounts (docs/design/task-accounts.md), said at the top of the task.
    pub account_note: Option<AccountNoteView>,
    /// The account chosen for this task's writer ([`AccountView::id`]): only it is used. None: the one chosen for the
    /// agent, switching when one runs out.
    pub account: Option<String>,
    /// The live writer's account, independent of the saved choice, model controls, and usage provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_account: Option<String>,
    /// A launch override, even on an untitled task that has not received its first prompt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Available to task footers on hosts that support changing the writer's model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_controls: Option<ModelControlsView>,
    /// The writer was last started without the model chosen for the task, on its own default (said at the top of the
    /// task, until closed).
    pub model_note: Option<ModelNoteView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelControlsView {
    /// A change in place uses the running account. Otherwise the menu follows the next launch.
    pub account: Option<String>,
    pub live: bool,
    /// Changing it here also makes it the agent's default for new sessions: its own command does that.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub saves_default: bool,
    /// The running terminal's model, and its reasoning level, are chosen in the agent's own menus, which
    /// `open_model_menu` opens.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub model_menu: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub effort_menu: bool,
    pub supports_effort: bool,
    pub effort: Option<String>,
    pub default_model: Option<String>,
    pub default_effort: Option<String>,
    /// What the running agent really works with, as it says itself: the model's full id, and the level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_in_use: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort_in_use: Option<String>,
}

/// An agent started without the model chosen for its task: the event's number (closing the note remembers it), the
/// agent (plugin id), the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelNoteView {
    pub seq: u64,
    pub agent: String,
    pub model: String,
}

/// The task's agent and its accounts: waiting for usage to come back, couldn't start after switching, or went on with
/// another account (until the user speaks to it). Agents by plugin id, accounts by their folder ([`AccountView::id`]),
/// empty for the default one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum AccountNoteView {
    /// `until`: when usage is back (Unix milliseconds), when known. `choose`: no account is left it may go on with by
    /// itself, so the user chooses one. `signed_out`: its account's sign-in expired, and the others ran out.
    #[serde(rename_all = "camelCase")]
    Waiting { seq: u64, agent: String, until: Option<u64>, choose: bool, signed_out: bool },
    #[serde(rename_all = "camelCase")]
    Failed { seq: u64, agent: String, to: String },
    /// `apart`: in a new session, as the new account can't open the old one's conversations.
    #[serde(rename_all = "camelCase")]
    Switched {
        seq: u64,
        agent: String,
        from: String,
        to: String,
        apart: bool,
        /// `from` was signed out, not out of usage.
        signed_out: bool,
    },
}

/// 换账号时开的新会话：事件编号（关掉提示时按它记住）、原来会话的上下文和模型窗口（token）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FreshSessionView {
    pub seq: u64,
    pub tokens: u64,
    pub window: u64,
}

/// 写代码的 Agent 在等你选：提示的事件编号（回答时带上）、问题、说明和选项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingView {
    pub seq: u64,
    pub question: String,
    pub detail: String,
    pub options: Vec<String>,
    /// A form instead of options (answered with the `answer_form` command).
    pub questions: Vec<duolo_core::Question>,
}

/// 调度 bot 拆出来的方案。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanView {
    pub id: u64,
    pub title: String,
    /// Unix 毫秒，界面按它把方案插进和 bot 的对话。
    pub created_at: u64,
    pub items: Vec<PlanItemView>,
    /// 新建、删除的定时任务。
    pub automations: Vec<PlanAutomationView>,
    /// Generic actions (clean, archive…).
    pub actions: Vec<PlanActionView>,
    /// Actions the bot ran on its own under the settings, not a plan waiting for approval.
    pub direct: bool,
    /// Started without approval because the autonomy setting allowed it.
    pub auto: bool,
    pub agreement: Option<String>,
    pub conflicts: Vec<String>,
    /// `proposed`（等你批准）、`approved`、`discarded`。
    pub status: duolo_core::PlanStatus,
    pub decided_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItemView {
    pub title: String,
    pub prompt: String,
    /// 新建任务的项目名；接着做已有任务时是那个任务的项目。
    pub project: Option<String>,
    /// 接着做的已有任务。
    pub task: Option<u64>,
    /// 谁写、谁审，没指定的是默认。
    pub writer: ReviewerView,
    pub reviewer: ReviewerView,
    pub review: bool,
    pub review_note: Option<String>,
    pub files: Vec<String>,
    /// The repositories a new task changes, the main one first; empty for one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<String>,
    /// 批准后建好（或接着做）的任务。
    pub created: Option<u64>,
    /// Unticked when approved.
    pub skipped: bool,
}

/// One action in a plan: the title and detail the action wrote, its risk, the bot's reason, and the outcome once run.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanActionView {
    pub kind: String,
    pub title: String,
    pub detail: String,
    /// The task it concerns; clicking opens it.
    pub task: Option<u64>,
    /// `read`, `reversible`, `hard`, `external`; None for an unknown action (the plugin that provided it is gone).
    pub risk: Option<duolo_core::Risk>,
    pub reason: Option<String>,
    /// Once run: `done`, `failed`, `skipped`.
    pub status: Option<duolo_core::ActionStatus>,
    pub note: String,
}

/// 方案里的一个定时任务。删除的带着那个定时任务现在的名字和时间表。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanAutomationView {
    /// 删除的定时任务编号；新建时为 None。
    pub remove: Option<u64>,
    pub name: String,
    pub cron: String,
    pub prompt: String,
    /// 每次在哪个项目里新建任务（项目名）；发进已有任务的是那个任务的项目。
    pub project: Option<String>,
    /// 每次发进的已有任务。
    pub task: Option<u64>,
    /// 接下来几次的时间（Unix 秒），批准前看清楚时间表写得对不对。
    pub next_runs: Vec<u64>,
    /// 批准后建好的定时任务。
    pub created: Option<u64>,
    /// Unticked when approved.
    pub skipped: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewerView {
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewView {
    pub finished_at: u64,
    pub ok: bool,
    /// `pass`、`issues`、`rework` 或 `unknown`（没有判断标记）。
    pub verdict: &'static str,
    /// 必须修改的问题数（`verdict` 为 `issues` 时）。
    pub issues: u32,
    pub summary: String,
    pub output: String,
    /// 第几轮，从 1 开始。
    pub round: u32,
    /// 谁审的；旧数据里没有时为 null。
    pub reviewer: Option<ReviewerView>,
    pub self_review: bool,
    /// 为什么审（调度或命令行发起时说明的）。
    pub reason: Option<String>,
    /// What the user asked the reviewer to look at.
    pub focus: Option<String>,
    /// 逐条问题；结论没照格式写时为空，只显示整段结论。
    pub findings: Vec<FindingView>,
    /// The base branch this round compared with, when the task has been based on another since: its verdict is
    /// not about the current change.
    pub stale_base: Option<String>,
    /// What a reviewer that isn't read-only was found to have done though told not to.
    pub overstepped: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FindingView {
    pub revision: u64,
    pub id: u32,
    /// `critical`、`suggestion` 或 `style`。
    pub severity: &'static str,
    pub location: Option<String>,
    pub text: String,
    pub reply: Option<FindingReplyView>,
    /// `accepted`（同意不改）、`must_fix`（还是要改）；没决定过时为 null。
    pub decision: Option<&'static str>,
    /// 还要处理：没改、也没有被同意不改。
    pub open: bool,
    /// Handed to an agent to fix.
    pub sent: bool,
    /// Queued in Duolo waiting to be delivered to the agent. Left out when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
    /// Goes back to be fixed by default: P0, or an unverified possible blocker (`Finding::blocking`).
    pub blocking: bool,
    /// Looked at as it is now, the review closed: it no longer waits in Duolo Bot's list (`Finding::looked`).
    pub looked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FindingReplyView {
    pub fixed: bool,
    pub note: String,
    pub at: u64,
}

/// A way a chat-mode agent offers to sign in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginView {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Run in a terminal (`api.setupStart` with `chatLogin`); else the agent does it (`api.chatSignIn`).
    pub terminal: bool,
}

impl From<duolo_engine::Login> for LoginView {
    fn from(login: duolo_engine::Login) -> Self {
        Self { id: login.id, name: login.name, description: login.description, terminal: login.terminal.is_some() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentView {
    pub id: u32,
    pub kind: String,
    pub name: String,
    pub role: Role,
    pub status: Status,
    /// 当前进程的编号，变化时界面要重新订阅输出。
    pub session: Option<u64>,
    /// 在哪里运行：`terminal`（它自己的命令行）或 `chat`（界面自己画对话）。
    pub surface: &'static str,
    /// It can switch between its terminal and chat mode (an agent that runs only in chat mode can't).
    pub chat: bool,
    /// 聊天模式下正在写的话、在想、在用的工具。
    pub draft: Option<DraftView>,
    /// 聊天模式下出错的原因（Agent 自己说的，不翻译）。
    pub error: Option<String>,
    /// Chat mode was refused until the user signs in: the ways the agent offers (names in its own words). Left out
    /// when there are none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub logins: Vec<LoginView>,
    /// Chat mode stopped because it could not pick its earlier session up: the user may start a new conversation
    /// (`chat_new_session`). Left out otherwise.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub session_lost: bool,
    /// 运行项目初始化命令的终端。
    pub setup: bool,
    /// 初始化命令还没运行（界面打开任务时打开终端面板，一挂上就运行）。
    pub setup_pending: bool,
    /// Its exit code when it quit right after starting (`Engine::early_exit`): it most likely could not start.
    pub early_exit: Option<u32>,
    /// How many messages are queued in Duolo waiting to be delivered to this agent. Left out when zero.
    #[serde(skip_serializing_if = "is_zero")]
    pub queued_messages: usize,
    /// Some of them don't go by themselves: held since the user stopped the agent in chat mode. Left out when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub queued_held: bool,
    /// Chat mode: the user's messages it has not read yet, in the order they go. Left out when there are none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<WaitingMessageView>,
    /// Chat mode: how full its context is, once it said so. Left out before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextView>,
    /// Chat mode: the subagents and commands it runs beside its turn. Left out when there are none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub background: Vec<BackgroundView>,
    /// The terminal input box may hold something Duolo didn't send (the next message goes after it). Left out when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub input_held: bool,
    /// A paired phone shows this terminal and may type into it. Left out when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub phone_watching: bool,
    /// That phone shows the terminal at its own size (narrower here until typing here). Left out when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub phone_fitted: bool,
    /// A browser (`duolo serve --web`) shows the terminal at its own size, in the same way. Left out when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub browser_fitted: bool,
}

/// A message in chat mode the agent has not read yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingMessageView {
    /// For `withdraw_waiting` and `send_waiting_now`.
    pub id: u64,
    pub text: String,
    pub images: Vec<duolo_core::Image>,
    /// It can still be taken back.
    pub removable: bool,
    /// Its place among those waiting can still change: the agent was not handed it.
    pub movable: bool,
    /// The user stopped the agent: it goes when the user sends it, or writes something else.
    pub held: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextView {
    pub tokens: u64,
    /// How many fit; 0 when not known.
    pub window: u64,
}

/// A subagent or a command the agent runs beside its turn (`stop_background`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundView {
    pub id: String,
    /// The call that started it, for `tool_detail`.
    pub call: String,
    pub name: String,
    pub command: bool,
    /// What it does now.
    pub doing: String,
    /// How many tools it used.
    pub tools: u32,
    pub started_at: u64,
    pub stoppable: bool,
}

impl From<duolo_engine::BackgroundTask> for BackgroundView {
    fn from(task: duolo_engine::BackgroundTask) -> Self {
        let duolo_engine::BackgroundTask { id, call, name, command, doing, tools, started_at, stoppable } = task;
        Self { id, call, name, command, doing, tools, started_at, stoppable }
    }
}

/// A command or skill the agent takes at the start of a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatCommandView {
    /// With the sign it starts with.
    pub name: String,
    pub description: String,
    /// What to write after it.
    pub hint: String,
}

/// A message of the user's the chat can go back to before (`rewind_chat`), by its event's number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindPointView {
    pub seq: u64,
    /// The task's files can go back too.
    pub files: bool,
}

fn waiting_message_view(waiting: duolo_engine::Waiting) -> Option<WaitingMessageView> {
    let duolo_engine::Waiting { message, removable, movable } = waiting;
    let images = message.images.into_iter().map(|a| a.image).collect();
    Some(WaitingMessageView {
        id: message.delivery?,
        text: message.text,
        images,
        removable,
        movable,
        held: message.held,
    })
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// 聊天模式下 Agent 正在做的事，还没记成事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftView {
    pub text: String,
    pub thinking: bool,
    /// The end of what it thinks, for agents that tell. Left out when empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub thought: String,
    pub tool: Option<String>,
    pub target: Option<String>,
}

impl From<Draft> for DraftView {
    fn from(draft: Draft) -> Self {
        let (tool, target) = draft.tool.map_or((None, None), |(tool, target)| (Some(tool), Some(target)));
        Self { text: draft.text, thinking: draft.thinking, thought: draft.thought, tool, target }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Writer,
    Reviewer,
    /// 任务里另开的终端。
    Shell,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    NotStarted,
    Running,
    NeedsInput,
    Idle,
    Exited,
    Failed,
}

impl From<AgentStatus> for Status {
    fn from(status: AgentStatus) -> Self {
        match status {
            AgentStatus::NotStarted => Self::NotStarted,
            AgentStatus::Running => Self::Running,
            AgentStatus::NeedsInput => Self::NeedsInput,
            AgentStatus::Idle => Self::Idle,
            AgentStatus::Exited(exit) if exit.success => Self::Exited,
            AgentStatus::Exited(_) => Self::Failed,
        }
    }
}

/// Settings → Appearance: the themes to pick from, the user's choice, and what is wrong with theme plugins.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceView {
    pub themes: Vec<ThemeView>,
    pub visuals: Vec<duolo_plugin_host::themes::Visuals>,
    /// A theme id or `auto`.
    pub theme: String,
    pub theme_light: String,
    pub theme_dark: String,
    pub problems: Vec<PluginProblemView>,
    /// Where theme plugins go (`~/.duolo/plugins`), shown as a hint.
    pub plugins_dir: String,
    /// Sounds plugins play when a task needs you, is done, or failed.
    pub sounds: Vec<SoundView>,
    /// 0–100.
    pub sound_volume: u8,
    pub sound_muted: bool,
    /// Contrast of borders and secondary text, in percent.
    pub appearance_contrast: u8,
    /// How solid floating surfaces are, in percent.
    pub glass_opacity: u8,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundView {
    /// `needs_you`, `done`, `failed`.
    pub event: duolo_plugin_api::manifest::SoundEvent,
    pub plugin: String,
    pub file: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeView {
    /// `<plugin id>/<theme id>`.
    pub id: String,
    pub label: String,
    pub plugin: String,
    /// `light` or `dark`: the page's `color-scheme`.
    pub base: &'static str,
    /// Groups the variants of one look into one card; `None` means the plugin groups them.
    pub family: Option<String>,
    /// CSS variable (without `--`) → value.
    pub vars: BTreeMap<String, String>,
    pub wallpaper: Option<WallpaperView>,
}

/// A theme's wallpaper; the UI loads it from `duolo-plugin://…/<plugin>/<file>`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperView {
    pub plugin: String,
    pub file: String,
    pub video: bool,
    pub blur: u32,
    pub opacity: f64,
    /// `sidebar`, `terminal`.
    pub behind: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginProblemView {
    /// Plugin id, or its folder when the manifest could not be read.
    pub plugin: String,
    pub error: bool,
    /// In the current language.
    pub message: String,
}

/// Reads the plugins again (cheap: a few small files), so a theme copied into `~/.duolo/plugins` shows up
/// the next time Appearance opens, without restarting.
pub fn appearance(paths: &Paths, registry: &duolo_plugin_host::Registry) -> AppearanceView {
    use duolo_plugin_host::registry::Origin;
    use duolo_plugin_host::themes::{sounds, themes, Choice};

    let settings = Settings::load(&paths.settings_file()).unwrap_or_default();
    let choice = Choice::from_settings(&settings);
    let themes = themes(registry)
        .into_iter()
        .map(|t| ThemeView {
            id: t.id,
            label: t.label,
            plugin: t.plugin,
            base: t.base.name(),
            family: t.family,
            vars: t.resolved.vars,
            wallpaper: t.wallpaper.map(|w| WallpaperView {
                plugin: w.plugin,
                file: w.file,
                video: w.video,
                blur: w.blur,
                opacity: w.opacity,
                behind: w.behind,
            }),
        })
        .collect();
    // Problems of plugins that offer themes, or whose manifest could not be read (they might).
    let problems = registry
        .iter()
        .filter(|p| p.origin != Origin::Builtin)
        .filter(|p| p.manifest.as_ref().is_none_or(|m| !m.contributes.themes.is_empty()))
        .flat_map(|p| {
            let id = p.id();
            p.problems.iter().map(move |problem| PluginProblemView {
                plugin: id.clone(),
                error: problem.is_error(),
                message: problem.message(),
            })
        })
        .collect();
    AppearanceView {
        themes,
        theme: choice.theme,
        theme_light: choice.light,
        theme_dark: choice.dark,
        problems,
        plugins_dir: paths.plugins().display().to_string(),
        visuals: duolo_plugin_host::themes::visuals(registry),
        sounds: sounds(registry)
            .into_iter()
            .map(|s| SoundView { event: s.event, plugin: s.plugin, file: s.file })
            .collect(),
        sound_volume: settings.sound_volume(),
        sound_muted: settings.sound_muted(),
        appearance_contrast: settings.appearance_contrast(),
        glass_opacity: settings.glass_opacity(),
    }
}

/// One plugin on Settings → Plugins (docs/plugin-p0.md, step 4). Mirrors `PluginInfo` in `lib/api.ts`: the host's
/// `PluginInfo`, plus each capability described in the user's language with the backend's high-risk flag.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfoView {
    #[serde(flatten)]
    pub info: duolo_plugin_host::PluginInfo,
    /// `capabilities`, in the same order, ready to show.
    pub capability_info: Vec<CapabilityView>,
}

impl From<duolo_plugin_host::PluginInfo> for PluginInfoView {
    fn from(info: duolo_plugin_host::PluginInfo) -> Self {
        let capability_info = info.capabilities.iter().map(|name| CapabilityView::new(name)).collect();
        Self { info, capability_info }
    }
}

/// Settings → Plugins → Discover (`CatalogView` in `lib/api.ts`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogView {
    pub entries: Vec<CatalogEntryView>,
    /// Catalogs that could not be fetched (their cached copy is shown).
    pub errors: Vec<String>,
    /// When the index in use was fetched, Unix seconds; `None` when never.
    pub fetched_at: Option<u64>,
}

/// A catalog plugin (`CatalogEntry` in `lib/api.ts`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntryView {
    pub id: String,
    pub name: String,
    /// In the user's language when the catalog has it.
    pub description: String,
    pub version: String,
    pub author: String,
    pub tags: Vec<String>,
    pub homepage: Option<String>,
    pub icon: Option<String>,
    pub execution: String,
    /// What it asks for, as the catalog lists it; the consent dialog shows the installed manifest's.
    pub capability_info: Vec<CapabilityView>,
    /// The catalog that lists it.
    pub catalog: String,
    /// The version installed now; `None` when not installed.
    pub installed: Option<String>,
}

impl CatalogEntryView {
    pub fn new(listed: &duolo_plugin_host::catalog::Listed, installed: Option<String>) -> Self {
        let e = &listed.entry;
        Self {
            id: e.id.clone(),
            name: if e.name.is_empty() { e.id.clone() } else { e.name.clone() },
            description: e.localized_description().to_string(),
            version: e.version.clone(),
            author: e.author.clone(),
            tags: e.tags.clone(),
            homepage: e.homepage.clone(),
            icon: e.icon.clone(),
            execution: e.execution.clone(),
            capability_info: e.capabilities.iter().map(|c| CapabilityView::new(c)).collect(),
            catalog: listed.catalog.clone(),
            installed,
        }
    }
}

/// What installing put in place (`InstalledPlugin` in `lib/api.ts`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledView {
    pub id: String,
    /// Runs code and waits for the user's agreement: the page shows the consent dialog.
    pub needs_consent: bool,
}

/// What a capability lets a plugin do (`CapabilityInfo` in `lib/api.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityView {
    /// As the manifest names it, e.g. `task:read`.
    pub name: String,
    /// In the user's language; an unknown name is shown as it is.
    pub text: String,
    /// Acts for the user in a way they might not expect (`Capability::high_risk`).
    pub high_risk: bool,
}

impl CapabilityView {
    pub fn new(name: &str) -> Self {
        match duolo_plugin_api::Capability::parse(name) {
            Some(capability) => Self {
                name: name.into(),
                text: duolo_plugin_host::gate::describe(&capability),
                high_risk: capability.high_risk(),
            },
            None => Self { name: name.into(), text: name.into(), high_risk: false },
        }
    }
}

/// Settings → Plugins: every plugin, whether this is safe mode, and where plugins are installed.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginsView {
    pub plugins: Vec<PluginInfoView>,
    pub widgets: Vec<duolo_plugin_host::widgets::WidgetInfo>,
    /// Which plugin draws each view compiled into the app (`terminal`, `changes`, `review`, `database`).
    pub views: Vec<duolo_plugin_host::actions::ViewInfo>,
    /// Native contributions (`task_sources`, `naming_providers`) and the plugin offering each.
    pub natives: Vec<duolo_plugin_host::actions::NativeInfo>,
    /// What plugins put in the interface outside the task toolbar (`entries`): project menu items, sidebar
    /// buttons, by slot.
    pub entries: Vec<duolo_plugin_host::actions::EntryInfo>,
    pub node: Option<duolo_plugin_host::NodeInfo>,
    pub safe: bool,
    pub dir: String,
}

/// A plugin's toolbar button or "More" menu item (docs/plugin-p0.md, step 7). Mirrors `TaskAction` in `lib/api.ts`.
pub use duolo_plugin_host::actions::TaskActionInfo as TaskActionView;

/// 一种 Agent 的名字和图标。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginView {
    pub id: String,
    pub package: Option<&'static str>,
    pub name: String,
    /// 单色 SVG，界面当作遮罩用；没有时显示首字母。
    pub icon: Option<String>,
    /// Optional multicolor SVG logo used on desktop when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    /// 图标的颜色，没有时跟随文字颜色。
    pub color: Option<String>,
    /// 能不能用来审阅。
    pub reviews: bool,
    /// 能不能在聊天模式下运行。
    pub chat: bool,
    /// It reviews with read-only tools (`Engine::reviews_read_only`); otherwise it is told not to change anything and
    /// checked afterwards.
    pub reviews_read_only: bool,
    /// It can be used with more than one account.
    pub accounts: bool,
    /// When one of them runs out it says so, and the next takes over by itself (`Plugin::reports_limits`).
    pub switches_accounts: bool,
    /// One can't open another's conversations: going on with another starts a new session (`Plugin::sessions_apart`).
    pub sessions_apart: bool,
    /// Settings → AI accounts has something to show or do about its account (`Plugin::has_account`).
    pub has_account: bool,
    /// What to type in it to sign in, when it has no command for that (`Plugin::login_command`).
    pub login_command: Option<String>,
    /// Its usage-limit resets are used in the agent itself, opened with this command (`Plugin::reset_command`).
    pub reset_command: Option<String>,
    /// The provider's page for using them.
    pub reset_page: Option<String>,
    /// What the user can save for reading its accounts' usage (`Plugin::usage_keys`).
    pub usage_keys: Vec<UsageKeyView>,
    /// 在终端里能选的权限。
    pub permissions: Vec<Permission>,
    /// 聊天模式下能选的权限。
    pub chat_permissions: Vec<Permission>,
    /// Added in Settings → Agents, so it can be removed there.
    pub custom: bool,
    /// Runs only in chat mode: an ACP agent without a terminal interface.
    pub chat_only: bool,
    /// As Duolo Bot it gets the bot's instructions only in the conversation, asked to read them first: it takes
    /// them in none of its declared ways (`Plugin::bot_surface`).
    pub bot_by_message: bool,
    /// A model can be chosen for it in the terminal (`[models]`); in chat mode one always can.
    pub models: bool,
    /// Its tools that run a shell command, as its records name them.
    pub command_tools: Vec<String>,
}

/// One value the user can save for reading an account's usage.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageKeyView {
    pub name: String,
    /// `apiKey`, `cookie`, `group`, `workspace` or `region` (`global` / `china`).
    pub kind: &'static str,
}

impl PluginView {
    /// `custom_review`: a `review_command` in config.toml reviews in every agent's place ([`Engine::custom_review`]).
    /// Without the engine, so its lock isn't held for all of them.
    pub fn new(plugin: &Plugin, custom_review: bool) -> Self {
        Self {
            id: plugin.id().into(),
            package: plugin.package(),
            name: plugin.name().into(),
            icon: plugin.icon().map(Into::into),
            logo: plugin.logo().map(Into::into),
            color: plugin.icon_color().map(Into::into),
            reviews: custom_review || plugin.reviews(),
            chat: plugin.chat().is_some(),
            reviews_read_only: !custom_review && plugin.reviews_read_only(),
            accounts: plugin.account_env().is_some(),
            switches_accounts: plugin.switches_accounts(),
            sessions_apart: plugin.account_env().is_some() && plugin.sessions_apart(),
            has_account: plugin.has_account(),
            login_command: plugin.login_command().map(Into::into),
            reset_command: plugin.reset_command().map(Into::into),
            reset_page: plugin.reset_page().map(Into::into),
            usage_keys: plugin
                .usage_keys()
                .iter()
                .map(|key| UsageKeyView { name: key.env.clone(), kind: key.kind.as_str() })
                .collect(),
            permissions: plugin.permissions(),
            chat_permissions: duolo_engine::chat_permissions(plugin),
            custom: plugin.is_custom(),
            chat_only: plugin.chat_only(),
            bot_by_message: plugin.bot_surface().1 == duolo_engine::InstructionsVia::Message,
            models: plugin.picks_model(),
            command_tools: plugin.command_tools().to_vec(),
        }
    }
}

/// The models an agent offers with an account, for the new-task panel's model menu (docs/design/task-models.md).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsView {
    /// The account the picker resolved, including when the caller asked for Auto.
    pub account: String,
    /// As last listed; empty when never listed.
    pub models: Vec<duolo_core::models::ModelInfo>,
    /// The list is good for the terminal too (otherwise for chat mode only).
    pub terminal: bool,
    /// When it was listed (Unix seconds); null when never.
    pub checked_at: Option<u64>,
    /// It can be listed again without a session (the menu's refresh button).
    pub can_list: bool,
    /// Missing or perhaps out of date, and can be listed: the menu asks again with `refresh`.
    pub stale: bool,
    /// Terminal preferences set by the user's own launch arguments.
    pub model_overridden: bool,
    pub effort_overridden: bool,
}

/// 设置里的权限，和每种 Agent（插件 id）多带的参数、环境变量。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchSettingsView {
    /// 所有 Agent 的权限（没设置过时是都不问）。
    pub permission: Permission,
    pub agent_permissions: BTreeMap<String, Permission>,
    /// 照用户写的原样。
    pub agent_args: BTreeMap<String, String>,
    pub agent_env: BTreeMap<String, BTreeMap<String, String>>,
}

impl From<Settings> for LaunchSettingsView {
    fn from(s: Settings) -> Self {
        Self {
            permission: s.permission(),
            agent_permissions: s.agent_permissions,
            agent_args: s.agent_args,
            agent_env: s.agent_env,
        }
    }
}

/// 环境检查结果。文案由界面按 `kind` 翻译。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckView {
    /// `git`、`agent` 或 `voice`。
    pub kind: &'static str,
    /// Agent 的种类，其他检查为空。
    pub agent: String,
    /// 没安装时的安装命令（Agent 才有）。
    pub install: String,
    pub name: String,
    pub ok: bool,
    pub command: String,
    pub version: String,
    /// 装的版本太旧时，最低要求的版本。
    pub minimum: String,
    /// 本机装了的、用同一个账号的桌面客户端，没有时为空。
    pub app: String,
    /// That desktop app can be opened from Duolo.
    pub app_opens: bool,
    /// `command` isn't installed, but this other one of the same product is (enough for chat when `ok`); empty otherwise.
    pub part: String,
    /// Its command is there but can't be run.
    pub broken: bool,
    /// The file the user said it is, while in use; empty otherwise.
    pub location: String,
    /// 有没有登录；不知道时为 null。
    pub signed_in: Option<bool>,
    /// 能一键安装、太旧时能一键升级、能一键登录。
    pub can_install: bool,
    pub can_update: bool,
    pub can_sign_in: bool,
    /// 装了的能一键升级（不管旧不旧），有新版本时用。
    pub updatable: bool,
}

impl From<Check> for CheckView {
    fn from(check: Check) -> Self {
        let kind = match check.kind {
            CheckKind::Git => "git",
            CheckKind::Agent => "agent",
            CheckKind::Voice => "voice",
        };
        Self {
            kind,
            agent: check.agent,
            install: check.install,
            name: check.name,
            ok: check.ok,
            command: check.command,
            version: check.version,
            minimum: check.minimum,
            app: check.app,
            app_opens: check.app_opens,
            part: check.part,
            broken: check.broken,
            location: check.location,
            signed_in: check.signed_in,
            can_install: check.can_install,
            can_update: check.can_update,
            can_sign_in: check.can_sign_in,
            updatable: check.updatable,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffView {
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
}

impl From<DiffStat> for DiffView {
    fn from(stat: DiffStat) -> Self {
        Self { files: stat.files, insertions: stat.insertions, deletions: stat.deletions }
    }
}

/// 任务来源的 GitHub issue（任务页顶栏的链接）；新建任务时界面也用它交回选中的 issue。
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueView {
    pub number: u64,
    pub url: String,
    pub title: String,
}

impl From<&IssueRef> for IssueView {
    fn from(issue: &IssueRef) -> Self {
        Self { number: issue.number, url: issue.url.clone(), title: issue.title.clone() }
    }
}

impl From<IssueView> for IssueRef {
    fn from(issue: IssueView) -> Self {
        Self { number: issue.number, url: issue.url, title: issue.title }
    }
}

/// 选中的 issue：拼好的需求和分支名里 issue 的那一段，界面填进输入框。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueDraftView {
    pub issue: IssueView,
    pub prompt: String,
    /// 例如 `issue-123-fix-login`，新分支是 `duolo/<任务编号>-<它>`。
    pub branch_label: String,
}

impl From<SourceDraft> for IssueDraftView {
    fn from(draft: SourceDraft) -> Self {
        let reference = IssueRef { number: draft.number, url: draft.url, title: draft.title };
        Self { branch_label: reference.branch_label(), prompt: draft.prompt, issue: (&reference).into() }
    }
}

/// `by_recent`：项目按你最近动过的排，否则按你拖好的顺序（`State::projects` 的顺序）。
pub fn snapshot(engine: &mut Engine, by_recent: bool) -> Snapshot {
    let state: State = engine.state().clone();
    let closing: Vec<_> = state.tasks.iter().map(|t| t.id).filter(|id| engine.is_closing(*id)).collect();
    let dispatch = engine.dispatch_enabled();
    let projects = state
        .projects
        .iter()
        .filter(|project| dispatch || state.bot_project.as_ref() != Some(&project.id))
        .map(|project| {
            // 正在关闭的任务先不显示（停 Agent、保存改动要几秒）；没关成会再出现。
            let tasks: Vec<_> = state
                .tasks_of(&project.id)
                .filter(|task| !closing.contains(&task.id))
                .map(|task| (engine.touched_at(task.id), task_view(engine, task, &project.root)))
                .collect();
            let latest = tasks.iter().map(|(at, _)| *at).max();
            let scratch = state.scratch_project.as_ref() == Some(&project.id);
            let view = ProjectView {
                id: project.id.0.clone(),
                // Quick tasks' project is named in the user's language, not after its folder.
                name: if scratch { duolo_core::t("quick.project") } else { project.name.clone() },
                root: project.root.display().to_string(),
                setup: project.setup.clone(),
                tasks: by_touch(tasks),
            };
            (latest, view)
        })
        .collect();
    let projects = if by_recent { projects_by_touch(projects) } else { projects.into_iter().map(|(_, p)| p).collect() };
    // Quick tasks' project comes after the user's own, whatever the order: it is not one of them.
    let mut projects: Vec<ProjectView> = projects;
    if let Some(scratch) = &state.scratch_project {
        if let Some(at) = projects.iter().position(|p| p.id == scratch.0) {
            let view = projects.remove(at);
            projects.push(view);
        }
    }
    let summary = engine.summary();
    Snapshot {
        projects,
        projects_by_recent: by_recent,
        automations: {
            let latest = duolo_engine::automation::LatestRuns::new(&state);
            state.automations.iter().map(|a| automation_view(&state, &latest, a)).collect()
        },
        automations_project: state.automations_project.clone().map(|p| p.0),
        scratch_project: state.scratch_project.clone().filter(|p| state.project(p).is_some()).map(|p| p.0),
        bot: state.bot.filter(|id| dispatch && state.task(*id).is_some()).map(|id| id.0),
        dispatch,
        bot_project: state.bot_project.clone().map(|p| p.0),
        plans: if dispatch {
            state.plans.iter().map(|plan| plan_view(engine, &state, plan)).collect()
        } else {
            Vec::new()
        },
        bot_ask: engine.bot_ask().map(|(at, ask)| BotAskView { at, question: ask.question, options: ask.options }),
        running: summary.running,
        needs_input: summary.needs_input,
    }
}

/// See [`duolo_core::BotAsk`]; `at` is when the bot said it (Unix milliseconds), which tells one question from the next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAskView {
    pub at: u64,
    pub question: String,
    pub options: Vec<String>,
}

fn plan_view(engine: &Engine, state: &State, plan: &duolo_core::Plan) -> PlanView {
    let agent = |kind: &duolo_core::AgentKind| ReviewerView { kind: kind.0.clone(), name: engine.agents().name(kind) };
    let config = engine.config();
    PlanView {
        id: plan.id,
        title: plan.title.clone(),
        created_at: plan.created_at,
        items: plan
            .items
            .iter()
            .map(|item| {
                let project =
                    item.project.clone().or_else(|| item.task.and_then(|t| state.task(t)).map(|t| t.project.clone()));
                PlanItemView {
                    title: item.title.clone(),
                    prompt: item.prompt.clone(),
                    project: project.and_then(|p| state.project(&p).map(|p| p.name.clone())),
                    task: item.task.map(|t| t.0),
                    writer: agent(item.writer.as_ref().unwrap_or(&config.writer)),
                    reviewer: agent(item.reviewer.as_ref().unwrap_or(&config.reviewer)),
                    review: item.review,
                    review_note: item.review_note.clone(),
                    files: item.files.clone(),
                    repos: item.repos.clone(),
                    created: item.created.map(|t| t.0),
                    skipped: item.skipped,
                }
            })
            .collect(),
        automations: plan.automations.iter().map(|a| plan_automation_view(state, a)).collect(),
        actions: plan.actions.iter().map(|a| plan_action_view(engine, state, a)).collect(),
        direct: plan.direct,
        auto: plan.auto,
        agreement: plan.agreement.clone(),
        conflicts: plan.conflicts.clone(),
        status: plan.status,
        decided_at: plan.decided_at,
    }
}

fn plan_automation_view(state: &State, a: &duolo_core::PlanAutomation) -> PlanAutomationView {
    let existing = a.remove.and_then(|id| state.automation(id));
    let name = existing.map_or_else(|| a.name.clone(), |e| e.name.clone());
    let cron = existing.map_or_else(|| a.cron.clone(), |e| e.cron.clone());
    let project = existing
        .map(|e| e.project.clone())
        .or_else(|| a.project.clone())
        .or_else(|| a.task.and_then(|t| state.task(t)).map(|t| t.project.clone()));
    PlanAutomationView {
        remove: a.remove.map(|id| id.0),
        name,
        prompt: existing.map_or_else(|| a.prompt.clone(), |e| e.prompt.clone()),
        project: project.and_then(|p| state.project(&p).map(|p| p.name.clone())),
        task: existing.and_then(|e| e.task).or(a.task).map(|t| t.0),
        next_runs: next_runs(&cron, 3),
        cron,
        created: a.created.map(|id| id.0),
        skipped: a.skipped,
    }
}

fn plan_action_view(engine: &Engine, state: &State, a: &duolo_core::PlanAction) -> PlanActionView {
    let action = engine.action(&a.kind).ok();
    let described = action.as_ref().map(|x| x.describe(state, &a.params)).unwrap_or_default();
    PlanActionView {
        kind: a.kind.clone(),
        title: if described.title.is_empty() { a.kind.clone() } else { described.title },
        detail: described.detail,
        task: described.task.map(|t| t.0),
        risk: action.map(|x| x.risk()),
        reason: a.reason.clone(),
        status: a.outcome.as_ref().map(|o| o.status),
        note: a.outcome.as_ref().map(|o| o.note.clone()).unwrap_or_default(),
    }
}

/// 时间表接下来的 `n` 次（Unix 秒），写错了的为空。
pub fn next_runs(cron: &str, n: usize) -> Vec<u64> {
    let mut at = duolo_core::text::now_secs();
    let mut runs = Vec::new();
    while runs.len() < n {
        let Some(next) = duolo_engine::automation::next_run(cron, at) else { break };
        runs.push(next);
        at = next;
    }
    runs
}

/// 项目里的任务：要你处理的、进行中的、做完的；同一组里你最近动过的（`at`，Unix 毫秒）在前，一样时编号大的在前。
/// 不按 Agent 的动静排，免得两个任务同时在做时来回换位置（手机列表看的是谁有更新，见 mobile/contract/behavior.json）。
fn by_touch(mut tasks: Vec<(u64, TaskView)>) -> Vec<TaskView> {
    tasks.sort_by(|(a_at, a), (b_at, b)| {
        a.state.group().cmp(&b.state.group()).then(b_at.cmp(a_at)).then(b.id.cmp(&a.id))
    });
    tasks.into_iter().map(|(_, task)| task).collect()
}

/// 项目按里面你最近动过的任务排，新的在前；没有任务的排在后面，保持原来的顺序。
fn projects_by_touch(mut projects: Vec<(Option<u64>, ProjectView)>) -> Vec<ProjectView> {
    projects.sort_by(|(a, _), (b, _)| b.cmp(a));
    projects.into_iter().map(|(_, project)| project).collect()
}

fn automation_view(
    state: &State,
    latest: &duolo_engine::automation::LatestRuns,
    automation: &Automation,
) -> AutomationView {
    let runs = automation
        .runs
        .iter()
        .rev()
        .map(|run| {
            let (outcome, task, code, params) = match &run.outcome {
                RunOutcome::Starting => ("starting", None, None, Default::default()),
                RunOutcome::Started { task } => ("started", Some(task.0), None, Default::default()),
                RunOutcome::Skipped { reason } => ("skipped", None, Some(reason.clone()), Default::default()),
                RunOutcome::Failed { error, params } => ("failed", None, Some(error.clone()), params.clone()),
            };
            let manual = run.trigger == RunTrigger::Manual;
            let result = run.result.clone();
            let stopped = latest.stopped(state, automation.id, run);
            RunView {
                scheduled_for: run.scheduled_for,
                at: run.at,
                manual,
                outcome,
                task,
                code,
                params,
                result,
                stopped,
            }
        })
        .collect();
    AutomationView {
        id: automation.id.0,
        name: automation.name.clone(),
        project: automation.project.0.clone(),
        task: automation.task.map(|t| t.0),
        prompt: automation.prompt.clone(),
        agent: automation.agent.as_ref().map(|a| a.0.clone()),
        base: automation.base.clone(),
        account: automation.account.clone(),
        cron: automation.cron.clone(),
        enabled: automation.enabled,
        auto_paused: automation.auto_paused,
        next_run_at: automation.enabled.then_some(automation.next_run_at).flatten(),
        run_requested: automation.run_requested,
        runs,
    }
}

fn task_view(engine: &mut Engine, task: &Task, project_root: &std::path::Path) -> TaskView {
    let agents = task
        .agents
        .iter()
        .map(|agent| AgentView {
            id: agent.id,
            kind: agent.kind.0.clone(),
            name: engine.agents().name(&agent.kind),
            role: match agent.role {
                AgentRole::Writer => Role::Writer,
                AgentRole::Reviewer => Role::Reviewer,
                AgentRole::Shell => Role::Shell,
            },
            status: engine.agent_status(task.key(agent.id)).into(),
            session: engine.session_id(task.key(agent.id)),
            surface: match engine.surface_of(task.key(agent.id)) {
                Surface::Terminal => "terminal",
                Surface::Chat => "chat",
            },
            chat: agent.role == AgentRole::Writer
                && engine.plugin_in(task.id, &agent.kind).is_ok_and(|p| p.chat().is_some())
                && !engine.chat_only(&agent.kind),
            draft: engine.chat_draft(task.key(agent.id)).map(Into::into),
            error: engine.chat_error(task.key(agent.id)),
            logins: engine.chat_logins(task.key(agent.id)).into_iter().map(Into::into).collect(),
            session_lost: engine.chat_session_lost(task.key(agent.id)),
            setup: agent.setup,
            setup_pending: agent.setup && !agent.launched,
            early_exit: engine.early_exit(task.key(agent.id)),
            queued_messages: engine.queued_messages(task.key(agent.id)),
            queued_held: engine.queued_held(task.key(agent.id)),
            context: engine
                .chat_context(task.key(agent.id))
                .map(|c| ContextView { tokens: c.tokens, window: c.window }),
            background: engine.chat_background(task.key(agent.id)).into_iter().map(Into::into).collect(),
            waiting: engine.waiting_messages(task.key(agent.id)).into_iter().filter_map(waiting_message_view).collect(),
            input_held: engine.input_held(task.key(agent.id)),
            phone_watching: engine.terminal_watched(task.key(agent.id)),
            phone_fitted: engine.phone_fitted(task.key(agent.id)) && !engine.browser_fitted(task.key(agent.id)),
            browser_fitted: engine.browser_fitted(task.key(agent.id)),
        })
        .collect();
    let state = {
        let writer = task.agent_with_role(AgentRole::Writer).map(|a| task.key(a.id));
        let status = writer.map_or(AgentStatus::NotStarted, |key| engine.agent_status(key));
        let since = writer.and_then(|key| engine.status_since(key)).unwrap_or(0);
        // 以前启动过、这次还没恢复的：照上次记下的状态显示，不算未启动。
        let (code, since) = match (status, writer) {
            (AgentStatus::NotStarted, Some(key)) => engine.resting_status(key).unwrap_or((status.code(), since)),
            _ => (status.code(), since),
        };
        // A review that compared with another base says nothing about this one.
        let current = task.review.as_ref().filter(|r| r.other_base(&task.base).is_none());
        let verdict = current.map(|r| (r.ok, r.verdict()));
        let review = current.zip(verdict).map(|(r, (ok, verdict))| ReviewFacts {
            ok,
            verdict: verdict.code(),
            finished_at: r.finished_at * 1000,
        });
        // Waiting out a usage limit or failed to start after switching accounts: the agent may sit idle meanwhile, but
        // the task waits for the user (docs/design/task-accounts.md). So when its chat was refused until the user
        // signs in: it did not crash.
        let signing_in = writer.is_some_and(|key| !engine.chat_logins(key).is_empty());
        if engine.quota_wait(task.id).is_some() || engine.restart_failed(task.id).is_some() || signing_in {
            TaskState::NeedsYou
        } else {
            TaskState::of(code, engine.review_started_at(task.id).is_some(), review, since)
        }
    };
    let digest = engine.digest(task.id);
    let account_note = account_note(engine, task, &digest);
    let writer = task.agent_with_role(AgentRole::Writer);
    let started_account = writer.and_then(|a| engine.started_account(task.key(a.id)));
    let selected = task.model.as_ref().filter(|m| writer.is_some_and(|a| a.kind == m.agent));
    let model = selected.filter(|m| !m.id.is_empty()).map(|m| m.id.clone());
    let model_controls = writer.and_then(|a| {
        let key = task.key(a.id);
        let (model_in_use, effort_in_use) = engine.model_in_use(key).map_or((None, None), |(m, e)| (Some(m), e));
        let chat = engine.surface_of(key) == Surface::Chat;
        let live = engine.can_set_model_live(key);
        let (model_menu, effort_menu) = (engine.has_model_menu(key, false), engine.has_model_menu(key, true));
        let plugin = engine.plugin_in(task.id, &a.kind).ok()?;
        if !chat && !plugin.picks_model() {
            return None;
        }
        let (default_model, default_effort) = engine.model_defaults(key);
        Some(ModelControlsView {
            saves_default: live && !chat && plugin.switch_saves_default(),
            model_menu,
            effort_menu,
            default_model,
            default_effort,
            model_in_use,
            effort_in_use,
            supports_effort: plugin.picks_effort(chat),
            live,
            // The account whose models apply: the running chat's, else the one it starts with next. Without one
            // chosen for the task that is the agent's chosen account, so the menu follows a switch of it.
            account: if live {
                started_account.clone()
            } else if !task.account.as_ref().is_some_and(|chosen| chosen.agent == a.kind) {
                Some(engine.chosen_account_id(&a.kind))
            } else {
                None
            },
            effort: selected.and_then(|m| m.effort.clone()),
        })
    });
    TaskView {
        id: task.id.0,
        title: task.title.clone(),
        prompt: task.prompt.clone(),
        untitled: task.prompt.is_empty() && task.images.is_empty() && duolo_core::text::is_default_title(&task.title),
        branch: task.branch.clone(),
        base: task.base.clone(),
        worktree: task.folder().display().to_string(),
        created_at: task.created_at,
        agents,
        reviewer: {
            let kind = engine
                .running_reviewer(task.id)
                .cloned()
                .or_else(|| engine.reviewer_of(task.id).ok())
                .unwrap_or_else(|| engine.config().reviewer.clone());
            ReviewerView { name: engine.agents().name(&kind), kind: kind.0 }
        },
        repo: task
            .repo
            .as_deref()
            .and_then(|repo| repo.strip_prefix(project_root).ok())
            .map(|rel| rel.display().to_string())
            .unwrap_or_default(),
        checkouts: if task.spans_repos() {
            task.checkouts()
                .iter()
                .map(|c| CheckoutView {
                    name: c.name.unwrap_or_default().to_string(),
                    branch: c.branch.to_string(),
                    base: c.base.to_string(),
                })
                .collect()
        } else {
            Vec::new()
        },
        can_self_review: !task.in_place
            && task.agent_with_role(AgentRole::Writer).is_some_and(|a| engine.can_self_review(task.id, &a.kind)),
        reviewing_since: engine.review_started_at(task.id),
        reviewing_read_only: engine.review_only_reads(task.id),
        reviewing_base: engine.review_base(task.id),
        review_progress: engine.review_progress(task.id),
        review_preview: engine.review_preview(task.id).iter().map(|f| finding_view(f, false)).collect(),
        state,
        resumable: engine.resumable_writers(task.id).into_iter().map(|kind| kind.0).collect(),
        forked_from: task.forked_from.map(|id| id.0),
        automation: task.automation.map(|id| id.0),
        issue: task.issue.as_ref().map(Into::into),
        permission: task.permission,
        in_place: task.in_place,
        existing_branch: task.existing_branch,
        plan: task.plan,
        diff: digest.diff.map(|(files, insertions, deletions)| DiffView { files, insertions, deletions }),
        last: digest.last,
        waiting: digest.prompt.filter(|_| state == TaskState::NeedsYou).map(|p| WaitingView {
            seq: p.seq,
            question: p.question,
            detail: p.detail,
            options: p.options,
            questions: p.questions,
        }),
        // Said once: gone once the user spoke in the new session.
        fresh_session: digest
            .fresh
            .filter(|f| task.agent_with_role(AgentRole::Writer).is_some_and(|w| w.id == f.to))
            .filter(|f| !f.spoken)
            .map(|f| FreshSessionView { seq: f.seq, tokens: f.tokens, window: f.window }),
        account_note,
        account: engine.chosen_task_account(task.id),
        started_account,
        model_controls,
        // Only a refusal of this choice: one of an earlier choice of the same model is over.
        model_note: digest
            .model_unavailable
            .as_ref()
            .filter(|(seq, _, id)| model.as_ref() == Some(id) && selected.is_some_and(|m| *seq > m.since))
            .and_then(|(seq, agent, model)| {
                let agent = task.agent(*agent).filter(|a| a.role == AgentRole::Writer)?;
                Some(ModelNoteView { seq: *seq, agent: agent.kind.0.clone(), model: model.clone() })
            }),
        model,
        grants: engine.grant_counts(task.id),
        review: task.review.as_ref().map(|r| review_view(engine, task.id, r, &task.base)),
        earlier_reviews: task
            .earlier_reviews
            .iter()
            .rev()
            .map(|r| review_view(engine, task.id, r, &task.base))
            .collect(),
    }
}

/// See [`AccountNoteView`]. A switch to a new session isn't said here: [`FreshSessionView`] says it.
fn account_note(
    engine: &mut Engine,
    task: &duolo_core::Task,
    digest: &duolo_engine::Digest,
) -> Option<AccountNoteView> {
    let kind_of = |agent: u32| task.agent(agent).map(|a| a.kind.clone());
    // The folder of the account a token names (tokens are what events keep). One removed since stays its token: empty
    // is the default account.
    let folder = |engine: &Engine, kind: &duolo_core::AgentKind, token: &str| {
        engine.account_by_token(kind, token).unwrap_or_else(|| token.to_string())
    };
    if let Some(wait) = engine.quota_wait(task.id) {
        let until = wait.until.map(|s| s * 1000);
        return Some(AccountNoteView::Waiting {
            seq: wait.seq,
            agent: wait.kind.0.clone(),
            until,
            choose: wait.needs_choice,
            signed_out: wait.cause == duolo_engine::Cause::SignedOut,
        });
    }
    let switched = digest.switched.as_ref()?;
    let kind = kind_of(switched.agent)?;
    if engine.restart_failed(task.id) == Some(switched.seq) {
        let to = folder(engine, &kind, &switched.to);
        return Some(AccountNoteView::Failed { seq: switched.seq, agent: kind.0, to });
    }
    if !switched.resumed || switched.fresh || switched.spoken {
        return None;
    }
    let (from, to) = (folder(engine, &kind, &switched.from), folder(engine, &kind, &switched.to));
    // Since moved on to another account (the user switched): what it said is no longer how things are.
    let key = duolo_core::AgentKey { task: task.id, agent: switched.agent };
    if engine.started_account(key).is_some_and(|now| now != to) {
        return None;
    }
    Some(AccountNoteView::Switched {
        seq: switched.seq,
        agent: kind.0,
        from,
        to,
        apart: switched.apart,
        signed_out: switched.signed_out,
    })
}

/// `base` is the task's base now: a round that compared with another names it in `stale_base`.
pub(crate) fn review_view(engine: &Engine, task: duolo_core::TaskId, r: &Review, base: &str) -> ReviewView {
    let round = r.round.max(1);
    ReviewView {
        stale_base: r.other_base(base).map(String::from),
        self_review: r.self_review,
        finished_at: r.finished_at,
        ok: r.ok,
        verdict: r.verdict().code(),
        issues: r.verdict().issues(),
        summary: r.summary().to_string(),
        output: r.output.clone(),
        round,
        reviewer: r
            .reviewer
            .as_ref()
            .map(|kind| ReviewerView { name: engine.agents().name(kind), kind: kind.0.clone() }),
        reason: r.reason.clone(),
        focus: r.focus.clone(),
        findings: r.findings.iter().map(|f| finding_view(f, engine.is_finding_queued(task, round, f.id))).collect(),
        overstepped: r.overstepped.clone(),
    }
}

fn finding_view(f: &Finding, queued: bool) -> FindingView {
    FindingView {
        revision: f.revision,
        id: f.id,
        severity: match f.severity {
            Severity::Critical => "critical",
            Severity::Suggestion => "suggestion",
            Severity::Style => "style",
        },
        location: f.location.clone(),
        text: f.text.clone(),
        reply: f.reply.as_ref().map(|r| FindingReplyView { fixed: r.fixed, note: r.note.clone(), at: r.at }),
        decision: f.decision.map(|d| match d {
            Decision::Accepted => "accepted",
            Decision::MustFix => "must_fix",
        }),
        open: f.open(),
        sent: f.sent_at.is_some(),
        queued,
        blocking: f.blocking(),
        looked: f.looked_at(),
    }
}

/// 一种 Agent 的一个账号。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    /// 账号的文件夹，默认账号是空字符串。
    pub id: String,
    /// 从哪里来：`default`、`duolo`，或者别的软件的名字（例如 Orca）。
    pub source: String,
    /// 登录的邮箱，查不出来时为空。
    pub email: String,
    /// 有没有登录；不知道时为 null。
    pub signed_in: Option<bool>,
    /// 是不是现在选的。
    pub chosen: bool,
    /// The name the user gave it; empty for who is signed in.
    pub name: String,
    /// The user left it out of switching automatically.
    pub paused: bool,
    /// Its number for one nobody is known to be signed in to ("Account 2"): the order it was added in, whatever order
    /// the accounts are in now.
    pub number: usize,
    /// The names of the values saved for reading its usage ([`UsageKeyView::name`]); never the values.
    pub usage_keys: Vec<String>,
}

impl AccountView {
    pub fn new(
        account: &duolo_engine::Account,
        status: duolo_engine::AccountStatus,
        chosen: &str,
        (number, note): (usize, duolo_core::settings::AccountNote),
    ) -> Self {
        Self {
            name: note.name,
            paused: note.paused,
            number,
            usage_keys: note.usage_keys,
            id: account.id(),
            source: account_source(account),
            email: status.email.unwrap_or_default(),
            signed_in: status.signed_in,
            chosen: account.id() == chosen,
        }
    }
}

/// 一个账号的额度（左下角的摘要和详情、设置里的账号列表）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageView {
    /// Agent 的种类。
    pub agent: String,
    /// 账号的文件夹，默认账号是空字符串（同 [`AccountView::id`]）。
    pub account: String,
    /// 账号从哪里来（同 [`AccountView::source`]）。
    pub source: String,
    /// The name the user gave the account (as [`AccountView::name`]).
    pub name: String,
    /// 登录的邮箱，不知道时为空。
    pub email: String,
    /// 套餐（`Max 20x`、`Pro`…），不知道时为 null。
    pub plan: Option<String>,
    /// 订阅续到什么时候（Unix 秒）。
    pub renews_at: Option<u64>,
    /// 按窗口从短到长，按模型的排在后面；还没查到时为空。
    pub windows: Vec<UsageWindowView>,
    /// 超额用量 / 余额。
    pub extra: Option<ExtraUsageView>,
    /// Codex：还能用几次额度重置。
    pub reset_credits: Option<u32>,
    /// 显示的数据是什么时候查到的（Unix 秒）。
    pub checked_at: Option<u64>,
    /// Why the latest check failed: `signedOut`, `expired` (updates the next time the agent runs) or `failed`.
    pub problem: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindowView {
    /// 窗口多长：300 是 5 小时，10080 是一周。
    pub minutes: u32,
    /// 只算某个模型的窗口（`Opus`）；null 是所有模型合起来的。
    pub model: Option<String>,
    /// 用了多少，0–100。
    pub percent: f64,
    /// 什么时候重新计算（Unix 秒），不知道时为 null。
    pub resets_at: Option<u64>,
    /// 颜色：`normal`、`warning`（80% 起）、`critical`（95% 起）。
    pub level: &'static str,
    /// 节奏：照现在的速度什么时候用完（Unix 秒），早于重新计算时才有；null 是用不完或者看不出来。
    pub runs_out_at: Option<u64>,
}

/// 订阅额度之外另外付费的用量。
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExtraUsageView {
    /// Claude 的超额用量：本月花了多少、上限多少。
    #[serde(rename_all = "camelCase")]
    Spend { currency: String, spent: f64, limit: Option<f64> },
    /// Purchased credits balance.
    #[serde(rename_all = "camelCase")]
    Credits { balance: f64, unlimited: bool },
    /// Prepaid monetary balance (e.g. DeepSeek API balance).
    #[serde(rename_all = "camelCase")]
    Balance { currency: String, balance: f64 },
}

impl UsageView {
    pub fn new(usage: duolo_engine::usage::AccountUsage) -> Self {
        use duolo_engine::usage::{pace, UsageLevel, UsagePace, UsageProblem};
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let windows = usage
            .windows
            .into_iter()
            .map(|w| UsageWindowView {
                runs_out_at: match pace(&w, now) {
                    Some(UsagePace::Fast { runs_out_at }) => Some(runs_out_at),
                    _ => None,
                },
                minutes: w.minutes,
                model: w.model,
                percent: w.percent,
                resets_at: w.resets_at,
                level: match UsageLevel::of(w.percent) {
                    UsageLevel::Normal => "normal",
                    UsageLevel::Warning => "warning",
                    UsageLevel::Critical => "critical",
                },
            })
            .collect();
        Self {
            agent: usage.agent.0,
            account: usage.account.id(),
            source: account_source(&usage.account),
            name: usage.name,
            email: usage.email.unwrap_or_default(),
            plan: usage.plan,
            renews_at: usage.renews_at,
            windows,
            extra: usage.extra.map(|extra| match extra {
                duolo_engine::Extra::Spend { currency, spent, limit } => {
                    ExtraUsageView::Spend { currency, spent, limit }
                }
                duolo_engine::Extra::Credits { balance, unlimited } => ExtraUsageView::Credits { balance, unlimited },
                duolo_engine::Extra::Balance { currency, balance } => ExtraUsageView::Balance { currency, balance },
            }),
            reset_credits: usage.reset_credits,
            checked_at: usage.checked_at,
            problem: usage.problem.map(|p| match p {
                UsageProblem::SignedOut => "signedOut",
                UsageProblem::Expired => "expired",
                UsageProblem::Failed => "failed",
            }),
        }
    }
}

fn account_source(account: &duolo_engine::Account) -> String {
    match &account.source {
        duolo_engine::AccountSource::Default => "default".to_string(),
        duolo_engine::AccountSource::Duolo => "duolo".to_string(),
        duolo_engine::AccountSource::App(name) => name.clone(),
    }
}

/// 检查更新的结果（设置的"关于"）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatesView {
    /// Duolo 的新版本，已经是最新时为 null。
    pub duolo: Option<ReleaseView>,
    /// 没查到 Duolo 有没有新版本（网络不通）。
    pub duolo_failed: bool,
    /// 各个 Agent 的最新版本，按 Agent 的种类；查不到的不在里面。
    pub agents: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseView {
    pub version: String,
    pub url: String,
    /// 能在应用里直接更新并重启（查到了签过名的更新包）；不能时只能打开下载页。
    pub installable: bool,
}

/// What the background check knows about the agents' releases (`agent-updates` event and `agent_updates`). The UI
/// compares them with the installed versions it already has (`Check`), so a finished update shows at once.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUpdatesView {
    /// "Check for agent updates in the background" is on: with it off, nothing is hinted.
    pub enabled: bool,
    /// The newest release of each agent, by plugin id.
    pub latest: std::collections::BTreeMap<String, String>,
    /// The release of each agent not to hint about, by plugin id.
    pub dismissed: std::collections::BTreeMap<String, String>,
    /// The release an update left each agent short of, by plugin id: not offered in the settings either.
    pub unreachable: std::collections::BTreeMap<String, String>,
}

/// 能自动安装的 Duolo 新版本（`app-update` 事件和 `pending_update`）。
#[derive(Debug, Clone, Serialize)]
pub struct AppUpdateView {
    pub version: String,
    /// 更新说明（`latest.json` 的 `notes`）。
    pub notes: Option<String>,
    /// Downloaded already: restarting takes a moment.
    pub ready: bool,
}

/// 任务改了哪些文件（任务页的"改动"面板），见 `duolo_git::Changes`。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesView {
    pub from: String,
    pub to: String,
    pub files: Vec<FileChangeView>,
    pub more: usize,
    pub uncommitted: bool,
    pub commits: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeView {
    pub path: String,
    pub old_path: Option<String>,
    /// added / modified / deleted / renamed
    pub kind: &'static str,
    pub insertions: u32,
    pub deletions: u32,
    pub binary: bool,
}

impl From<duolo_git::Changes> for ChangesView {
    fn from(c: duolo_git::Changes) -> Self {
        let files = c.files.into_iter().map(FileChangeView::from).collect();
        Self { from: c.from, to: c.to, files, more: c.more, uncommitted: c.uncommitted, commits: c.commits }
    }
}

impl From<duolo_git::FileChange> for FileChangeView {
    fn from(f: duolo_git::FileChange) -> Self {
        use duolo_git::ChangeKind;
        FileChangeView {
            kind: match f.kind {
                ChangeKind::Added => "added",
                ChangeKind::Modified => "modified",
                ChangeKind::Deleted => "deleted",
                ChangeKind::Renamed => "renamed",
            },
            path: f.path,
            old_path: f.old_path,
            insertions: f.insertions,
            deletions: f.deletions,
            binary: f.binary,
        }
    }
}

/// One file of a pull request on its host (see `duolo_git::RemoteFile`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileView {
    pub file: FileChangeView,
    pub diff: FileDiffView,
    /// null where the host keeps no "viewed" mark (GitLab).
    pub viewed: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFilesView {
    pub files: Vec<RemoteFileView>,
    pub more: bool,
}

impl From<duolo_git::RemoteFiles> for RemoteFilesView {
    fn from(r: duolo_git::RemoteFiles) -> Self {
        let files = r
            .files
            .into_iter()
            .map(|f| RemoteFileView { file: f.change.into(), diff: f.diff.into(), viewed: f.viewed })
            .collect();
        Self { files, more: r.more }
    }
}

/// The diff of one file.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffView {
    pub hunks: Vec<HunkView>,
    pub binary: bool,
    pub too_large: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HunkView {
    pub section: String,
    pub old_start: u32,
    pub new_start: u32,
    pub lines: Vec<DiffLineView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLineView {
    /// context / added / deleted
    pub kind: &'static str,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

impl From<duolo_git::FileDiff> for FileDiffView {
    fn from(d: duolo_git::FileDiff) -> Self {
        use duolo_git::LineKind;
        let line = |l: duolo_git::DiffLine| DiffLineView {
            kind: match l.kind {
                LineKind::Context => "context",
                LineKind::Added => "added",
                LineKind::Deleted => "deleted",
            },
            old: l.old,
            new: l.new,
            text: l.text,
        };
        let hunks = d
            .hunks
            .into_iter()
            .map(|h| HunkView {
                section: h.section,
                old_start: h.old_start,
                new_start: h.new_start,
                lines: h.lines.into_iter().map(line).collect(),
            })
            .collect();
        Self { hunks, binary: d.binary, too_large: d.too_large, truncated: d.truncated }
    }
}

/// One entry in a task's workspace file tree.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskFileEntryView {
    pub path: String,
    pub dir: bool,
}

/// Workspace file listing for the Files tab in the task side panel.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskFilesView {
    pub entries: Vec<TaskFileEntryView>,
    pub truncated: bool,
}

impl From<duolo_engine::ops::TaskFiles> for TaskFilesView {
    fn from(f: duolo_engine::ops::TaskFiles) -> Self {
        Self {
            entries: f.entries.into_iter().map(|e| TaskFileEntryView { path: e.path, dir: e.dir }).collect(),
            truncated: f.truncated,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preview {
    Markdown,
    Html,
    Image,
}

/// A file as the side panel shows it. Neither `text` nor `preview`: only another app can open it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentView {
    /// Relative to the task's folder (with `/`) when inside it, otherwise absolute. Opens the same file again.
    pub path: String,
    pub text: Option<DocumentText>,
    pub preview: Option<Preview>,
    /// Where the preview protocol serves the file: `/<token>/<file>`, and files next to it alike.
    pub token: Option<String>,
    pub file: Option<String>,
    /// The address of an HTML page with its scripts running; None when it can only be shown without.
    pub page: Option<String>,
    /// Changes when the file does.
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentText {
    pub content: String,
    pub first_line: usize,
    pub shown_lines: usize,
    pub total_lines: usize,
    pub truncated: bool,
}

/// A whole text file to edit (see `duolo_engine::ops::EditText`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditView {
    pub content: String,
    pub version: String,
    pub format: String,
}

/// One of the user's notes (see `duolo_engine::ops::Note`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteView {
    pub path: String,
    pub title: String,
    pub excerpt: String,
    pub modified: u64,
}

impl From<duolo_engine::ops::Note> for NoteView {
    fn from(n: duolo_engine::ops::Note) -> Self {
        Self { path: n.path, title: n.title, excerpt: n.excerpt, modified: n.modified }
    }
}

/// 合并的结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergedView {
    pub base: String,
    pub commit: String,
    pub fast_forward: bool,
    /// 先提交了没提交的改动。
    pub committed: bool,
    /// 基准分支检出在哪个文件夹（文件跟着更新了）；没检出时为 null。
    pub worktree: Option<String>,
    /// The remote the branch and the merge were pushed to; null when not pushed.
    pub pushed: Option<String>,
}

/// What merging a task into its base would do now (see `duolo_git::MergeCheck`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeCheckView {
    /// The base branch it checked against.
    pub base: String,
    pub ahead: bool,
    pub uncommitted: bool,
    pub conflicts: Vec<String>,
    /// The repository has a remote to push the merge to.
    pub has_remote: bool,
}

/// PR 能合并到哪些分支（见 `duolo_git::PrTarget`）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrTargetView {
    pub forge: Option<duolo_git::Forge>,
    pub template: Option<String>,
    pub remote: String,
    pub head: String,
    pub branches: Vec<String>,
    pub base: String,
    /// The remote's host when it isn't on GitHub: the branch is only pushed.
    pub pushed_only: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestView {
    pub forge: Option<duolo_git::Forge>,
    pub url: String,
    /// 这个分支本来就有开着的 PR，只推送了新提交。
    pub existed: bool,
    /// The remote's host when it isn't on GitHub: the branch was only pushed (`url`: the server's link, or empty).
    pub pushed_only: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ReviewBase {
    pub branch: String,
    pub title: String,
    pub forge: duolo_git::Forge,
    pub number: u64,
}

/// One repository of a task and what checking its code host found.
#[derive(Debug, Serialize)]
pub struct HostingCheckView {
    pub name: String,
    #[serde(flatten)]
    pub diagnosis: duolo_git::Diagnosis,
}

/// What a review action returns: the engine's outcome, with the remote files in the client's diff shape.
#[derive(Debug, Serialize)]
pub struct HostedResult {
    #[serde(flatten)]
    pub outcome: duolo_engine::hosted::Outcome,
    pub files: Option<RemoteFilesView>,
}

impl From<duolo_engine::hosted::Outcome> for HostedResult {
    fn from(mut outcome: duolo_engine::hosted::Outcome) -> Self {
        let files = outcome.files.take().map(RemoteFilesView::from);
        Self { outcome, files }
    }
}

/// A task's repository and its branch's pull request (see `changes::task_pull_requests`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoPrView {
    pub name: String,
    pub branch: String,
    pub pr: Option<PrStatusView>,
    pub error: Option<String>,
    /// No remote, or one on a host Duolo only pushes to: no reviews to show.
    pub unhosted: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrStatusView {
    pub forge: duolo_git::Forge,
    pub head: String,
    pub base: String,
    pub mergeable: &'static str,
    pub number: u64,
    pub url: String,
    pub title: String,
    /// `open`, `merged` or `closed`.
    pub state: String,
    pub draft: bool,
    /// `failure`, `pending`, `success` or `neutral`.
    pub checks: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What one turn of the 250 ms snapshot loop costs, and how big the snapshot is, for `projects` projects of
    /// `tasks` tasks each: the median and the 95th percentile in microseconds over `rounds` turns.
    fn measure_snapshot_loop(projects: usize, tasks: usize, rounds: usize) -> Vec<(&'static str, f64)> {
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path().join(".duolo"));
        {
            let mut engine = duolo_engine::Engine::open(paths.clone()).unwrap();
            for p in 0..projects {
                let root = dir.path().join(format!("project-{p}"));
                std::fs::create_dir_all(&root).unwrap();
                engine.add_project(&root).unwrap();
            }
        }
        let mut state: serde_json::Value = serde_json::from_slice(&std::fs::read(paths.state_file()).unwrap()).unwrap();
        let ids: Vec<String> =
            state["projects"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_string()).collect();
        let mut all = Vec::new();
        for (p, project) in ids.iter().enumerate() {
            for t in 0..tasks {
                let id = p * tasks + t + 1;
                all.push(serde_json::json!({
                    "id": id, "project": project, "title": format!("Task {id}"), "prompt": "Make it better",
                    "branch": format!("duolo/{id}"), "base": "main",
                    "worktree": dir.path().join(format!("wt-{id}")).display().to_string(),
                    "created_at": 1_700_000_000_000u64 + id as u64, "reviewer": "shell",
                    "agents": [{ "id": 1, "kind": "shell", "role": "shell" }]
                }));
            }
        }
        state["next_task_id"] = (all.len() + 1).into();
        state["tasks"] = all.into();
        std::fs::write(paths.state_file(), serde_json::to_vec(&state).unwrap()).unwrap();
        let mut engine = duolo_engine::Engine::open(paths).unwrap();
        let mut turn = || {
            engine.sync();
            engine.retry_failed_resumes();
            engine.poll_reviews();
            engine.deliver_inbox();
            let _ = engine.poll_events();
            snapshot(&mut engine, false)
        };
        for _ in 0..10 {
            turn();
        }
        let mut loop_us = Vec::new();
        let mut json_us = Vec::new();
        let mut bytes = 0;
        for _ in 0..rounds {
            let started = std::time::Instant::now();
            let snap = turn();
            loop_us.push(started.elapsed().as_secs_f64() * 1e6);
            let started = std::time::Instant::now();
            bytes = serde_json::to_vec(&snap).unwrap().len();
            json_us.push(started.elapsed().as_secs_f64() * 1e6);
        }
        let at = |v: &mut Vec<f64>, q: f64| {
            v.sort_by(f64::total_cmp);
            v[((v.len() - 1) as f64 * q) as usize]
        };
        vec![
            ("snapshot_loop_p50_us", at(&mut loop_us, 0.5)),
            ("snapshot_loop_p95_us", at(&mut loop_us, 0.95)),
            ("snapshot_json_p50_us", at(&mut json_us, 0.5)),
            ("snapshot_bytes", bytes as f64),
        ]
    }

    /// The performance baseline (`scripts/perf-baseline.sh`): the snapshot loop and the snapshot's size, against
    /// `scripts/perf/baseline-<system>-<machine>.json` when there is one. Measured on `main` the same way before
    /// `view.rs` moved here (docs/design/wsl-host.md, section 6).
    #[test]
    #[ignore = "measures; run by scripts/perf-baseline.sh in release mode"]
    fn perf_baseline() {
        let now = measure_snapshot_loop(30, 20, 300);
        crate::perf::report("snapshot loop, 30 projects × 20 tasks", &now);
    }

    /// A chat refused until the user signs in: the task needs them, with the agent's ways to sign in; it did not crash.
    #[test]
    fn a_chat_refused_for_signing_in_needs_you() {
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path().join("home"));
        let fake = paths.root().join("agents/fake");
        std::fs::create_dir_all(&fake).unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../duolo-chat/tests/fixtures/pi-acp-0.0.36-signed-out.txt");
        let manifest = format!(
            "schema = 1\nid = \"fake\"\nname = \"Fake\"\ncommand = {:?}\n[chat]\nprotocol = \"acp\"\n\
             args = [\"plugins::workflow::recorded_agent\", \"--exact\", \"--nocapture\", \"--test-threads=1\"]\n\
             env = {{ {} = {:?} }}",
            std::env::current_exe().unwrap().display().to_string(),
            duolo_chat::testing::FIXTURE_ENV,
            fixture.display().to_string(),
        );
        std::fs::write(fake.join("agent.toml"), manifest).unwrap();
        let mut engine = duolo_engine::Engine::open(paths).unwrap();
        let project_dir = dir.path().join("project");
        std::fs::create_dir(&project_dir).unwrap();
        let project = engine.add_project(&project_dir).unwrap();
        let opts = duolo_engine::TaskOptions {
            writer: Some(duolo_core::AgentKind("fake".into())),
            surface: Some(duolo_core::Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "hi", &opts).unwrap();
        let writer = engine.state().task(task).unwrap().agent_with_role(AgentRole::Writer).unwrap().id;
        engine.start_agent(duolo_core::AgentKey { task, agent: writer }).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let view = loop {
            engine.sync();
            let snapshot = snapshot(&mut engine, false);
            let view = snapshot.projects.into_iter().flat_map(|p| p.tasks).find(|t| t.id == task.0).unwrap();
            if !view.agents[0].logins.is_empty() {
                break view;
            }
            assert!(std::time::Instant::now() < deadline, "not refused: {:?}", view.agents[0]);
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert_eq!(view.state, TaskState::NeedsYou);
        assert_eq!(view.agents[0].logins[0].id, "pi_terminal_login");
        engine.shutdown();
    }

    /// Went on with the default account after one that was removed since: a switch, not usage that is back.
    #[test]
    fn a_switch_from_a_removed_account_is_still_one() {
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path().join("home"));
        let folder = dir.path().join("project");
        std::fs::create_dir(&folder).unwrap();
        let mut engine = Engine::open(paths.clone()).unwrap();
        let project = engine.add_project(&folder).unwrap();
        let task = engine.create_task(&project, "Export orders").unwrap();
        let agent = engine.state().task(task).unwrap().agent_with_role(AgentRole::Writer).unwrap().id;
        drop(engine);
        let line = serde_json::json!({
            "task": task.0, "seq": 9, "at": 1, "type": "account_switched",
            "agent": agent, "from": "ab12cd34ef56ab78", "to": "", "resumed": true,
        });
        let log = paths.root().join("events").join(format!("{}.jsonl", task.0));
        let before = std::fs::read_to_string(&log).unwrap();
        std::fs::write(&log, format!("{before}{line}\n")).unwrap();
        let mut engine = Engine::open(paths).unwrap();
        let tasks = snapshot(&mut engine, false).projects.into_iter().flat_map(|p| p.tasks);
        let note = tasks.filter_map(|t| t.account_note).next();
        let Some(AccountNoteView::Switched { from, to, .. }) = note else { panic!("{note:?}") };
        assert_eq!((from.as_str(), to.as_str()), ("ab12cd34ef56ab78", ""));
    }

    #[test]
    fn an_untitled_task_exposes_its_model_before_launch() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = Engine::open(duolo_core::Paths::at(dir.path().join("home"))).unwrap();
        let folder = dir.path().join("project");
        std::fs::create_dir(&folder).unwrap();
        let project = engine.add_project(&folder).unwrap();
        let opts = duolo_engine::TaskOptions { model: Some("custom".into()), ..Default::default() };
        let id = engine.create_task_with(&project, "", &opts).unwrap();
        let view =
            snapshot(&mut engine, false).projects.into_iter().flat_map(|p| p.tasks).find(|t| t.id == id.0).unwrap();
        assert!(view.untitled);
        assert_eq!(view.model.as_deref(), Some("custom"));
        engine.shutdown();
    }

    /// The snapshot the UI gets for a fixed state: two tasks, one forked from the other and run in place, with the
    /// temporary folder written as `$ROOT`.
    fn golden_snapshot() -> String {
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path().join(".duolo"));
        let shop = dir.path().join("shop");
        std::fs::create_dir_all(&shop).unwrap();
        duolo_engine::Engine::open(paths.clone()).unwrap().add_project(&shop).unwrap();
        let mut state: serde_json::Value = serde_json::from_slice(&std::fs::read(paths.state_file()).unwrap()).unwrap();
        let worktree = |n: u32| shop.join(format!("wt{n}")).display().to_string();
        state["tasks"] = serde_json::json!([
            {
                "id": 1, "project": "shop", "title": "Fix the cart", "prompt": "Fix the cart total",
                "branch": "duolo/1-fix-the-cart", "base": "main", "worktree": worktree(1),
                "created_at": 1_700_000_000_000u64, "agents": [{ "id": 1, "kind": "shell", "role": "shell" }],
                "reviewer": "shell"
            },
            {
                "id": 2, "project": "shop", "title": "Try another way", "prompt": "", "branch": "duolo/2-try",
                "base": "main", "worktree": worktree(2), "created_at": 1_700_000_100_000u64, "agents": [],
                "forked_from": 1, "in_place": true, "reviewer": "shell"
            }
        ]);
        state["next_task_id"] = 3.into();
        std::fs::write(paths.state_file(), serde_json::to_vec(&state).unwrap()).unwrap();
        let mut engine = duolo_engine::Engine::open(paths).unwrap();
        let json = serde_json::to_string_pretty(&snapshot(&mut engine, false)).unwrap();
        // The folder as JSON writes it (Windows' backslashes are escaped), then `/` between path parts everywhere:
        // nothing else in this snapshot has a backslash.
        let root = serde_json::to_string(&dir.path().display().to_string()).unwrap();
        json.replace(&root[1..root.len() - 1], "$ROOT").replace("\\\\", "/")
    }

    /// The local snapshot is what it was before remote hosts existed: the reference file was written by `main`'s
    /// desktop code (before `view.rs` moved into this crate) from the same state. A change to the snapshot updates it
    /// on purpose: `DUOLO_UPDATE_GOLDEN=1 cargo test -p duolo-host local_snapshot`.
    #[test]
    fn local_snapshot_is_unchanged() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/local-snapshot.json");
        // Normalize the localized name before both checking and regenerating the English fixture.
        let name = serde_json::to_string(&duolo_core::t("agent.shell")).unwrap();
        let now = golden_snapshot().replace(&format!(r#""name": {name}"#), r#""name": "Terminal""#);
        if std::env::var_os("DUOLO_UPDATE_GOLDEN").is_some() {
            std::fs::write(path, &now).unwrap();
        }
        // Git may check the file out with Windows line endings.
        let stored = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
        assert_eq!(now, stored, "the snapshot the UI gets changed");
    }

    /// 按最近排时：动过的新的在前，没有任务的排在后面、保持原来的顺序。
    #[test]
    fn projects_by_touch_keeps_empty_projects_in_place() {
        let view =
            |id: &str| ProjectView { id: id.into(), name: id.into(), root: String::new(), setup: None, tasks: vec![] };
        let projects = vec![(None, view("a")), (Some(10), view("b")), (None, view("c")), (Some(20), view("d"))];
        let order: Vec<_> = projects_by_touch(projects).into_iter().map(|p| p.id).collect();
        assert_eq!(order, ["d", "b", "a", "c"]);
    }

    /// Every capability comes with its text and the backend's risk flag, including the usage ones the UI
    /// once showed as raw codes.
    #[test]
    fn capabilities_are_described_with_the_backend_risk_flag() {
        for capability in duolo_plugin_api::capability::FIXED {
            let view = CapabilityView::new(&capability.name());
            assert_ne!(view.text, view.name, "{} has no text", view.name);
            assert!(!view.text.starts_with("plugin.capability."), "{} has no text", view.name);
            assert_eq!(view.high_risk, capability.high_risk());
        }
        assert!(CapabilityView::new("agent:send").high_risk);
        let usage = CapabilityView::new("usage:read");
        assert_eq!(usage.text, duolo_core::t("plugin.capability.usageRead"));
        let net = CapabilityView::new("net:api.example.com");
        assert!(net.text.contains("api.example.com") && !net.high_risk);
        let unknown = CapabilityView::new("future:thing");
        assert_eq!((unknown.text.as_str(), unknown.high_risk), ("future:thing", false));
    }

    /// Appearance lists the built-in themes and installed theme plugins, reports broken theme plugins, and
    /// reads the choice from settings.
    #[test]
    fn appearance_lists_themes_problems_and_the_choice() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let install = |folder: &str, manifest: &str| {
            let path = paths.plugins().join(folder);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("duolo-plugin.toml"), manifest).unwrap();
        };
        let theme = "schema = 1\nid = \"acme.sakura\"\nname = \"Sakura\"\nversion = \"1.0.0\"\nexecution = \"data\"\n\
            [[contributes.themes]]\nid = \"sakura\"\nlabel = \"Sakura\"\nbase = \"light\"\n\
            colors = { bg = \"#fff5f7\", text = \"#3b2a2f\", accent = \"#e45c8a\" }\n";
        install("acme.sakura", theme);
        install("broken", "schema = 1\nid = ");
        install("acme.other", &theme.replace("acme.sakura", "acme.other").replace("\"#fff5f7\"", "\"pink\""));
        let settings = Settings {
            theme: Some("auto".into()),
            theme_light: Some("acme.sakura/sakura".into()),
            ..Default::default()
        };
        settings.save(&paths.settings_file()).unwrap();

        let view = appearance(
            &paths,
            &duolo_plugin_host::Registry::load(&paths, &duolo_plugin_host::Builtins::new(duolo_builtins::manifests())),
        );
        let ids: Vec<&str> = view.themes.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids[0], "duolo.theme-dark/dark");
        assert_eq!(ids.last().copied(), Some("acme.sakura/sakura"));
        let sakura = view.themes.iter().find(|t| t.id == "acme.sakura/sakura").unwrap();
        assert_eq!((sakura.base, sakura.vars["bg"].as_str()), ("light", "#fff5f7"));
        assert_eq!(sakura.family, None, "a theme without a family is grouped by its plugin");
        assert_eq!(view.themes[0].vars["bg"], "#0a0a0c");
        assert_eq!((view.appearance_contrast, view.glass_opacity), (100, 80));
        assert_eq!(
            (view.theme.as_str(), view.theme_light.as_str(), view.theme_dark.as_str()),
            ("auto", "acme.sakura/sakura", "duolo.theme-dark/dark")
        );
        let broken: Vec<(&str, bool)> = view.problems.iter().map(|p| (p.plugin.as_str(), p.error)).collect();
        assert_eq!(broken, [("acme.other", true), ("broken", true)]);
        assert_eq!(view.plugins_dir, paths.plugins().display().to_string());
        assert_eq!((view.sound_volume, view.sound_muted), (Settings::DEFAULT_SOUND_VOLUME, false));
        assert!(view.sounds.is_empty());
    }
}
