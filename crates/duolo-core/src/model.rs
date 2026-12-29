//! 项目、任务和 Agent 的数据模型。
//!
//! 这些类型会被序列化到 `state.json`，以后也会作为守护进程与客户端之间协议的基础，
//! 所以字段只增不改，新增字段要带 `#[serde(default)]`。

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 项目 id，取仓库目录名，冲突时追加序号。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectId(pub String);

impl fmt::Display for ProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 任务 id，全局递增。
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TaskId(pub u64);

impl fmt::Display for TaskId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// 定时任务（自动运行）的 id，全局递增。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AutomationId(pub u64);

impl fmt::Display for AutomationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// 一个任务里某个 Agent 的全局标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AgentKey {
    pub task: TaskId,
    pub agent: u32,
}

/// 一个 git 仓库。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub root: PathBuf,
    /// 新任务的初始化命令（例如 `pnpm install`）：建好 worktree 后在任务里另开一个终端运行，
    /// Agent 照常启动、不等它。旧数据里没有：不运行。
    #[serde(default)]
    pub setup: Option<String>,
    /// Database connections from before the database was a plugin; the plugin moved them to its own storage.
    /// Kept as they were for older versions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub databases: Vec<serde_json::Value>,
    /// What the project's tasks may use of each plugin's resources unless set on the task: plugin id →
    /// resource id → level (levels are the plugin's own, e.g. `read`). Set through the plugin (`grants/*`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_grants: BTreeMap<String, BTreeMap<String, String>>,
    /// The project's repositories outside its folder (docs/design/multi-repo-tasks.md): added from elsewhere, or
    /// cloned next to a project that is itself a repository. Those in its folder are found by looking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_repos: Vec<PathBuf>,
    /// The branch a new task starts from in each of the project's repositories when the task chooses none (project
    /// settings): a local branch, or a remote one such as `origin/release`. Unset: the one checked out in it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub repo_bases: BTreeMap<PathBuf, String>,
}

/// 用哪个 Agent 插件（见 `duolo-agent`）。名字也是配置里 `[agents.<name>]` 的名字。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AgentKind(pub String);

impl AgentKind {
    /// 内置的终端：不是 AI，就是用户自己的 shell（见 `duolo_agent::Registry`）。
    pub const SHELL: &'static str = "shell";

    pub fn shell() -> Self {
        Self(Self::SHELL.into())
    }

    pub fn is_shell(&self) -> bool {
        self.0 == Self::SHELL
    }

    /// 找不到对应的插件时显示的名字：首字母大写。
    pub fn fallback_name(&self) -> String {
        let mut chars = self.0.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => String::new(),
        }
    }
}

/// Agent 在任务里的分工。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    /// 写代码。
    Writer,
    /// 只读审阅。
    Reviewer,
    /// 任务里另开的终端（用户自己的 shell），不是 AI。
    Shell,
}

impl AgentRole {
    /// 当前语言的"<agent> 写 / 审"。
    pub fn label(self, agent: &str) -> String {
        match self {
            Self::Writer => crate::tf("agentRole.writer", &[("agent", &agent)]),
            Self::Reviewer => crate::tf("agentRole.reviewer", &[("agent", &agent)]),
            Self::Shell => crate::t("agentRole.shell"),
        }
    }
}

/// Agent 在哪里运行。同一次会话可以来回切换。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    /// 在终端里运行它自己的命令行界面。
    #[default]
    Terminal,
    /// 通过它的结构化协议对话，界面由 Duolo 画（插件要有 `[chat]`）。
    Chat,
}

/// Agent 不问你能做多少事。启动时换成插件声明的参数（`[permissions]`），聊天模式下由协议设置，见 docs/agents.md。
/// 写进数据的值不能改。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// 不加参数，按 Agent 自己的设置。
    #[default]
    Own,
    /// 什么都先问。
    Ask,
    /// 改文件不问，运行命令要问。
    Edits,
    /// Agent 自己判断：安全的直接做，有风险的再问。
    Auto,
    /// 什么都不问。
    Full,
}

impl Permission {
    pub const ALL: [Self; 5] = [Self::Own, Self::Ask, Self::Edits, Self::Auto, Self::Full];
}

/// 任务里的一个 Agent。运行时状态（进程、屏幕）不在这里，由调度引擎持有。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSpec {
    pub id: u32,
    pub kind: AgentKind,
    pub role: AgentRole,
    /// 是否已经启动过。第一次启动带上需求，之后用恢复会话的参数启动。
    #[serde(default)]
    pub launched: bool,
    /// Agent 自己的会话编号（从它的会话记录里读到的），恢复时按它找回这一次会话。
    #[serde(default)]
    pub session: Option<String>,
    /// The account the session is in, for an agent that keeps each account's apart: its folder, empty for the default
    /// one. None for other agents, and when not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_account: Option<String>,
    /// A session explicitly picked from history must never fall back to a fresh conversation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
    /// 第一次启动时交给它的话；没有时用任务的需求。中途接手的 Agent 用它拿到交接说明。
    #[serde(default)]
    pub prompt: Option<String>,
    /// 中途被换下来的时候：之后换回它时，告诉它这期间发生了什么。
    #[serde(default)]
    pub left: Option<Departure>,
    /// 下次恢复会话后先发给它的话（换回来时，这期间发生了什么）。
    #[serde(default)]
    pub resume_note: Option<String>,
    /// 在终端里还是聊天模式下运行。旧数据里没有：终端。
    #[serde(default)]
    pub surface: Surface,
    /// 运行项目初始化命令的终端（见 [`Project::setup`]），界面上显示成"初始化"。
    #[serde(default)]
    pub setup: bool,
    /// Only the plugin that created an auxiliary shell may write to it through the plugin API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_owner: Option<String>,
    /// It was running when Duolo restarted itself (to update): resume its session when Duolo starts again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resume_on_start: bool,
}

impl AgentSpec {
    pub fn new(id: u32, kind: AgentKind, role: AgentRole) -> Self {
        Self {
            id,
            kind,
            role,
            launched: false,
            session: None,
            session_account: None,
            imported: false,
            prompt: None,
            left: None,
            resume_note: None,
            surface: Surface::Terminal,
            setup: false,
            resume_on_start: false,
            shell_owner: None,
        }
    }
}

/// Agent 中途被换下来的时候。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Departure {
    /// Unix 秒。
    pub at: u64,
    /// 当时任务事件的最后一条（之后的对话是它不知道的）。
    pub seq: u64,
    /// 当时代码的样子（包括没提交的改动），见 `duolo_git::snapshot_commit`；没记下来时为 None。
    #[serde(default)]
    pub commit: Option<String>,
}

/// 一个任务：一段需求、一个独立的 worktree，以及在里面工作的若干 Agent。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub project: ProjectId,
    pub title: String,
    pub prompt: String,
    pub branch: String,
    /// 创建任务时项目所在的分支，审阅和合并以它为基准。
    pub base: String,
    pub worktree: PathBuf,
    /// Unix 秒。
    pub created_at: u64,
    pub agents: Vec<AgentSpec>,
    /// 任务改的是项目里的哪个 git 仓库（主仓库的路径，worktree 从它创建）。
    /// 旧数据里没有：项目本身就是仓库。
    #[serde(default)]
    pub repo: Option<PathBuf>,
    /// 审阅用的 Agent。旧数据里没有，按配置里的默认审阅者。
    #[serde(default)]
    pub reviewer: Option<AgentKind>,
    /// 最近一次后台审阅的结果。
    #[serde(default)]
    pub review: Option<Review>,
    /// 之前几轮的审阅，旧的在前，只留最近 [`Task::KEEP_REVIEWS`] 轮。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_reviews: Vec<Review>,
    /// 中途换下来的 Agent。事件里的 Agent 编号还指着它们，编号也不再分给新的。
    #[serde(default)]
    pub retired: Vec<AgentSpec>,
    /// 从哪个任务分出来的（见 `Engine::fork_task`）。
    #[serde(default)]
    pub forked_from: Option<TaskId>,
    /// 由哪个定时任务自动建的（见 `duolo_engine::automation`）。
    #[serde(default)]
    pub automation: Option<AutomationId>,
    /// 从哪个 GitHub issue 建的（见 `duolo_engine::issues`）。
    #[serde(default)]
    pub issue: Option<IssueRef>,
    /// 写代码的 Agent 不问你能做多少事；没选过时按设置（见 `Settings::permission_for`）。
    #[serde(default)]
    pub permission: Option<Permission>,
    /// 直接在项目文件夹里运行：项目不是 git 仓库（或仓库还没有提交），没有自己的分支和工作目录。
    /// 这时 `worktree` 就是那个文件夹，`branch`、`base` 为空；看改动、审阅、合并、分出新任务都用不了，
    /// 关闭任务时也不动这个文件夹。
    #[serde(default)]
    pub in_place: bool,
    /// Its branch was there before it: the user chose to work right on it. Never renamed, nor deleted with a task that
    /// couldn't be made.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub existing_branch: bool,
    /// Database grants from before the database was a plugin (connection id → `read` / `write`, `None`: may
    /// not use); now in `plugin_grants`. Kept as they were for older versions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub databases: BTreeMap<String, Option<String>>,
    /// This task's own setting for plugin resources, over the project's: plugin id → resource id → level,
    /// `None` when it may not use the resource.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_grants: BTreeMap<String, BTreeMap<String, Option<String>>>,
    /// 别的设备发来的哪条命令建的（命令编号）：电脑在执行完、记下结果之前退出时，手机用同一个编号重发，
    /// 照它找回已经建好的任务，不再建一个。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// 调度 bot 按哪份方案建的（见 [`crate::dispatch`]），侧边栏按它把同一个需求的任务放在一起。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<crate::dispatch::PlanId>,
    /// Images that go with the request: the first agent gets them with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<crate::Image>,
    /// 别的进程（命令行、调度 bot）要发给写代码的 Agent 的话，由桌面应用取出来发送（Agent 进程属于它）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inbox: Vec<String>,
    /// Whether each `inbox` message, in the same order, was sent by the dispatch bot: only those make Duolo follow the
    /// task for the bot. A missing entry (data from older versions) counts as not the bot's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inbox_by_bot: Vec<bool>,
    /// Answers other processes (the dispatch bot's `duolo answer`) give to the prompt the agent waits on; the desktop app
    /// gives them like the inbox, and drops one whose prompt was answered meanwhile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<QueuedAnswer>,
    /// The account its writer uses, chosen for this task (docs/design/task-accounts.md): only that one, waiting
    /// when it runs out. None: the account chosen for its kind of agent, switching to the next when one runs out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<TaskAccount>,
    /// The model its writer uses, chosen for this task (docs/design/task-models.md). None: the agent's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<TaskModel>,
    /// The folder the agents run in when the task changes several repositories (docs/design/multi-repo-tasks.md): it
    /// holds the main worktree (`worktree`) and the `companions`' side by side. None for a task of one repository.
    /// Versions before it see the main repository only, and leave the others' worktrees on disk, changes and all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<PathBuf>,
    /// The other repositories the task changes, each checked out on the task's branch under `root`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub companions: Vec<Checkout>,
    /// Pull and merge requests of this task the user asked Duolo to keep an eye on, in the background
    /// (see `duolo_engine::watch`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub review_watches: Vec<ReviewWatch>,
}

/// A pull request (GitLab: merge request) watched for its checks, comments and merging: the user hears about each
/// change, and with `fix_ci` the writer gets failed checks to fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewWatch {
    /// Which of the task's checkouts it is from (its name; empty for the main one of a single repository).
    pub repo: String,
    pub number: u64,
    pub url: String,
    #[serde(default)]
    pub fix_ci: bool,
    /// How it was when last looked at; None before the first look (nothing is reported then).
    #[serde(default)]
    pub seen: Option<ReviewSeen>,
    /// The head commit whose failed checks were last sent to the writer: each push is sent once.
    #[serde(default)]
    pub fixed: String,
}

/// A watched review's state, as codes (`duolo_git::ReviewState::code`, `Checks::code`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewSeen {
    pub state: String,
    pub checks: String,
    pub head: String,
    /// Comments and reviews on it (`Hosting::activity`).
    pub activity: u64,
}

/// A repository a multi-repo task changes besides its main one (see [`Task::companions`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkout {
    /// The main checkout the worktree is made from.
    pub repo: PathBuf,
    /// The worktree's folder under the task's `root`, unique in the task: what the agents and the UI call it.
    pub name: String,
    pub branch: String,
    /// The branch it was made from; its changes are counted against it.
    pub base: String,
    pub worktree: PathBuf,
}

/// One of a task's checkouts as [`Task::checkouts`] lists them: the main one first.
#[derive(Debug, Clone, Copy)]
pub struct CheckoutRef<'a> {
    /// None for the main checkout of a task of one repository (it has no folder name of its own).
    pub name: Option<&'a str>,
    pub repo: Option<&'a Path>,
    pub branch: &'a str,
    pub base: &'a str,
    pub worktree: &'a Path,
}

/// An account chosen for a task's writer: for agents of `agent` only (an account belongs to a kind of agent; the
/// default one's `id` is empty for every kind).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskAccount {
    pub agent: AgentKind,
    /// The account's folder (`Account::id` in duolo-agent), empty for the default account.
    pub id: String,
}

/// A model chosen for a task's writer: for agents of `agent` only (a model id means something to one kind of agent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskModel {
    pub agent: AgentKind,
    /// The chosen id or alias. Empty for the agent's default: when only the effort was set, or the default was chosen
    /// for a session that would stay on another model.
    pub id: String,
    /// A level advertised by this model. None keeps the agent's own setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The task's last event when this was chosen: an agent refusing the model before that refused an earlier
    /// choice of it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub since: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// An option (from 0) picked for one prompt (its event number).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedAnswer {
    pub option: usize,
    pub prompt: u64,
}

/// 任务来源的 GitHub issue：只记链接、编号和当时的标题，内容已经写进需求里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueRef {
    pub number: u64,
    pub url: String,
    #[serde(default)]
    pub title: String,
}

impl IssueRef {
    /// The part of a new branch's name that comes from the issue: `issue-123-fix-login`, or `issue-123` when
    /// the title has no letters to use (`duolo/<task>-<label>`).
    pub fn branch_label(&self) -> String {
        let title = crate::text::slug(&self.title);
        if title == "task" && !self.title.to_ascii_lowercase().contains("task") {
            format!("issue-{}", self.number)
        } else {
            format!("issue-{}-{title}", self.number)
        }
    }
}

/// 定时任务：按时间表交给 Agent 一个需求。由桌面应用到点执行（Agent 进程属于启动它的进程）。
///
/// 在哪里做：`task` 有值时发进这个任务，接着上次的对话；否则每次在 `project` 里新建一个任务。
/// 不针对哪个项目的，`project` 是专门放定时任务的项目（[`State::automations_project`]）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Automation {
    pub id: AutomationId,
    pub name: String,
    pub project: ProjectId,
    /// 每次交给 Agent 的需求。
    pub prompt: String,
    /// 每次发进这个任务（接着对话），不新建任务。`project` 是它所在的项目。
    #[serde(default)]
    pub task: Option<TaskId>,
    /// 写代码的 Agent；没有时用配置里的默认。
    #[serde(default)]
    pub agent: Option<AgentKind>,
    /// 基于哪个分支；没有时用仓库当时的分支。
    #[serde(default)]
    pub base: Option<String>,
    /// 时间表：5 段的 cron（分 时 日 月 星期），按这台电脑的时区。
    pub cron: String,
    pub enabled: bool,
    /// 连续失败好几次被自动暂停的（恢复时清掉），界面上说明为什么停了。
    #[serde(default)]
    pub auto_paused: bool,
    /// 下一次的时间（Unix 秒）。时间表不合法时为 None。
    #[serde(default)]
    pub next_run_at: Option<u64>,
    /// 错过了多久以内还补跑一次（分钟），超过了记为错过。
    #[serde(default = "Automation::default_grace")]
    pub missed_grace_minutes: u32,
    /// 有人要求立即运行一次（命令行发的，桌面应用下一次检查时执行）。
    #[serde(default)]
    pub run_requested: bool,
    /// Unix 秒。
    pub created_at: u64,
    /// 最近几次执行，旧的在前，只留最近 [`Automation::KEEP_RUNS`] 次。
    #[serde(default)]
    pub runs: Vec<AutomationRun>,
    /// The account its tasks' writers use (`TaskAccount::id`); None: the one chosen for that kind of agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

impl Automation {
    /// 留多少次执行记录。
    pub const KEEP_RUNS: usize = 20;

    pub fn default_grace() -> u32 {
        12 * 60
    }

    /// 记下一次执行，超出的旧记录丢掉。
    pub fn push_run(&mut self, run: AutomationRun) {
        self.runs.push(run);
        let extra = self.runs.len().saturating_sub(Self::KEEP_RUNS);
        self.runs.drain(..extra);
    }

    /// 最近一次建了任务的执行所建的任务。
    /// 最近连着失败了几次（建任务失败，或建的任务没做成）；跳过的不算，也不打断。
    pub fn failures_in_a_row(&self) -> usize {
        self.runs
            .iter()
            .rev()
            .filter(|r| !matches!(r.outcome, RunOutcome::Skipped { .. } | RunOutcome::Starting))
            .take_while(|r| match (&r.result, &r.outcome) {
                (_, RunOutcome::Failed { .. }) => true,
                (Some(result), _) => result.status == RunStatus::Failed,
                (None, _) => false,
            })
            .count()
    }

    pub fn last_task(&self) -> Option<TaskId> {
        self.runs.iter().rev().find_map(|r| match r.outcome {
            RunOutcome::Started { task } => Some(task),
            _ => None,
        })
    }
}

/// 定时任务的一次执行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRun {
    /// 按时间表本该执行的时间（Unix 秒）；立即运行时是点的时间。
    pub scheduled_for: u64,
    /// 实际处理的时间（Unix 秒）。
    pub at: u64,
    pub trigger: RunTrigger,
    pub outcome: RunOutcome,
    /// 建的任务这一轮停下来后的结果（见 [`RunResult`]）；还在干活、没建成任务时没有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<RunResult>,
}

/// 定时任务一次执行最后怎么样：Agent 自己用 `duolo report` 报告的；没报告时 Duolo 按任务停下来时的状态
/// 和 Agent 最后一句话记。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunResult {
    pub status: RunStatus,
    /// 做了什么、发现了什么、要你做什么，几行字。
    pub summary: String,
    /// Unix 秒。
    pub at: u64,
    /// Agent 自己报告的；false 时是 Duolo 替它记的。报告过的不再被停下来时的状态覆盖。
    #[serde(default)]
    pub reported: bool,
    /// 等你太久，已经再提醒过一次（只提醒一次）。
    #[serde(default)]
    pub reminded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// 一切正常，不用你管；只进每天的汇总。
    Ok,
    /// 发现了要你看、要你定的事。
    Attention,
    /// 没做成。
    Failed,
    /// 停在等你确认、回答问题（还没做完，答完会接着做）。
    Waiting,
}

impl RunStatus {
    /// 要马上告诉你（和 bot）的，不等每天的汇总。
    pub fn urgent(self) -> bool {
        self != RunStatus::Ok
    }

    /// 语言包里的键后缀（`automation.result.<code>`）和命令行参数。
    pub fn code(self) -> &'static str {
        match self {
            RunStatus::Ok => "ok",
            RunStatus::Attention => "attention",
            RunStatus::Failed => "failed",
            RunStatus::Waiting => "waiting",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunTrigger {
    /// 按时间表。
    Scheduled,
    /// 用户点了立即运行。
    Manual,
}

/// 一次执行的结果。原因都是错误码，界面按语言显示。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunOutcome {
    /// 正在建任务（应用在这期间退出的话，下次检查时改成失败）。
    Starting,
    /// 建好了任务，Agent 开始干活。
    Started { task: TaskId },
    /// 没有执行：`reason` 是 `automation.skip.<reason>` 的后缀。
    Skipped { reason: String },
    /// 建任务失败：`error` 是 `error.<code>` 的后缀，`params` 是填进文案的参数。
    Failed {
        error: String,
        #[serde(default)]
        params: std::collections::BTreeMap<String, String>,
    },
}

/// 一次后台审阅的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    /// Unix 秒。
    pub finished_at: u64,
    /// 审阅命令是否正常结束。失败时 `output` 是错误说明。
    pub ok: bool,
    pub output: String,
    /// 这个任务的第几次审阅，从 1 开始。旧数据里没有（0），当作第 1 轮。
    #[serde(default)]
    pub round: u32,
    /// 谁审的。旧数据里没有。
    #[serde(default)]
    pub reviewer: Option<AgentKind>,
    /// A native first pass by the writer. The next independent review still covers the whole task.
    #[serde(default)]
    pub self_review: bool,
    /// 为什么审（调度或命令行发起时说明的）；你在界面上点的没有。
    #[serde(default)]
    pub reason: Option<String>,
    /// What the user asked the reviewer to look at (it was in the reviewer's instructions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    /// 从结论里读出的逐条问题（见 [`parse_findings`]）；自定义提示词没照格式写时为空，只看整段结论。
    #[serde(default)]
    pub findings: Vec<Finding>,
    /// The snapshot commit this round reviewed (`duolo_git::snapshot_commit`): the next round is told what changed
    /// since. Older data has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The base branch this round compared with. Older data has none (taken as the task's base).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// What a reviewer that isn't read-only was found to have done though told not to, in the user's language.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overstepped: Vec<String>,
}

/// 审阅提出的一条问题，以及之后的处理。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    #[serde(default)]
    pub revision: u64,
    /// 结论里的编号，写代码的 Agent 回应时用它。
    pub id: u32,
    pub severity: Severity,
    /// 文件和行号，例如 `src/order.rs:42`；没有时为 None。
    #[serde(default)]
    pub location: Option<String>,
    pub text: String,
    /// 写代码的 Agent 的回应。
    #[serde(default)]
    pub reply: Option<FindingReply>,
    /// 你对"不改"的决定。
    #[serde(default)]
    pub decision: Option<Decision>,
    /// When it was handed to an agent to fix (Unix seconds). One never sent was left as it is: later rounds are
    /// told not to raise it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<u64>,
    /// The revision the user looked at it in, closing the review ([`crate::Command::FindingsLooked`]): it no longer
    /// waits for them in Duolo Bot's list until it changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looked: Option<u64>,
    /// Handed back, and waiting in the desktop's queue to reach the agent (the input box holds a draft, the agent is
    /// starting): not to be handed back again meanwhile, from here or from another process (the command line, a
    /// phone). The desktop keeps it in step with its queue, and clears what it finds when it starts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
}

/// A finding's priority. Stored as the older names: `critical` is P0, `suggestion` P1 and `style` P2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// P0: goes wrong once merged, with a concrete failure; fixed before merging.
    Critical,
    /// P1: real, but doesn't block merging.
    Suggestion,
    /// P2: optional (style, naming, refactoring ideas).
    Style,
}

impl Severity {
    /// `P0`, `P1` or `P2`, as reviewers write it.
    pub fn priority(self) -> &'static str {
        match self {
            Self::Critical => "P0",
            Self::Suggestion => "P1",
            Self::Style => "P2",
        }
    }
}

/// 写代码的 Agent 对一条问题的回应（`duolo review reply`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindingReply {
    /// 改了；false 是不改。
    pub fixed: bool,
    /// 怎么改的，或者为什么不改。
    #[serde(default)]
    pub note: String,
    /// Unix 秒。
    pub at: u64,
}

/// 写代码的 Agent 不改时，你的决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// 同意不改。
    Accepted,
    /// 还是要改（已经交回给写代码的 Agent）。
    MustFix,
}

impl Finding {
    /// A newly reported issue has no replies or decisions yet.
    pub fn new(id: u32, severity: Severity, location: Option<String>, text: String) -> Self {
        Self {
            revision: 0,
            id,
            severity,
            location,
            text,
            reply: None,
            decision: None,
            sent_at: None,
            looked: None,
            queued: false,
        }
    }

    /// 还要处理：没改、也没有被你同意不改。
    pub fn open(&self) -> bool {
        !matches!(
            (&self.reply, self.decision),
            (Some(FindingReply { fixed: true, .. }), _) | (_, Some(Decision::Accepted))
        )
    }

    /// Looked at as it is now ([`Finding::looked`]).
    pub fn looked_at(&self) -> bool {
        self.looked == Some(self.revision)
    }

    /// The reviewer couldn't verify it: its text starts with "unverified" (see `DEFAULT_REVIEW_PROMPT`).
    pub fn unverified(&self) -> bool {
        let text = self.text.trim_start().trim_start_matches(['(', '[', '*', '_']);
        text.get(..10).is_some_and(|head| head.eq_ignore_ascii_case("unverified"))
    }

    /// Goes back to be fixed by default: P0, or a P1 that may block but wasn't verified (it still needs a check).
    pub fn blocking(&self) -> bool {
        match self.severity {
            Severity::Critical => true,
            Severity::Suggestion => self.unverified(),
            Severity::Style => false,
        }
    }
}

/// 从审阅结论里读出逐条问题。格式见 `DEFAULT_REVIEW_PROMPT`：每条一行，
/// `1. [critical] src/order.rs:42 — 问题和怎么改`，位置可以省略。不是这个格式的行跳过。
pub fn parse_findings(output: &str) -> Vec<Finding> {
    output.lines().filter_map(parse_finding).collect()
}

fn parse_finding(line: &str) -> Option<Finding> {
    let line = line.trim().trim_start_matches(['-', '*']).trim_start();
    let digits = line.find(|c: char| !c.is_ascii_digit())?;
    let id: u32 = line[..digits].parse().ok()?;
    let rest = line[digits..].strip_prefix(['.', ')'])?.trim_start();
    let rest = rest.strip_prefix('[')?;
    let (tag, rest) = rest.split_once(']')?;
    let severity = match tag.trim().to_ascii_lowercase().as_str() {
        "p0" | "critical" => Severity::Critical,
        "p1" | "suggestion" => Severity::Suggestion,
        "p2" | "style" => Severity::Style,
        _ => return None,
    };
    let rest = rest.trim();
    // 位置是分隔符前面不带空格的一段，看起来像路径（有 `/`、`.` 或 `:行号`）。
    let split = ["—", "–", " - ", ": "].iter().filter_map(|sep| rest.find(sep).map(|at| (at, sep.len()))).min();
    let (location, text) = match split {
        Some((at, len)) => {
            let head = rest[..at].trim().trim_matches('`');
            let looks_like_path = !head.is_empty() && !head.contains(' ') && head.contains(['/', '.', ':']);
            if looks_like_path {
                (Some(head.to_string()), rest[at + len..].trim())
            } else {
                (None, rest)
            }
        }
        None => (None, rest),
    };
    (!text.is_empty()).then(|| Finding::new(id, severity, location, text.to_string()))
}

/// The verdict marker a line starts with, and the summary after it. `[PASS]` and `[REWORK]` must be exact;
/// `[UNVERIFIED]` must be exactly that or `[UNVERIFIED n]`, so a heading like `[Unverified assumptions]` isn't taken
/// for one; `[ISSUES …]` stays as lenient as it always was, counting 1 when the number is missing or unreadable.
fn marker(line: &str) -> Option<(Verdict, &str)> {
    let (tag, summary) = line.strip_prefix('[')?.split_once(']')?;
    let tag = tag.trim().to_ascii_uppercase();
    let verdict = if tag == "PASS" {
        Verdict::Pass
    } else if let Some(n) = tag.strip_prefix("ISSUES") {
        Verdict::Issues(n.trim().parse().unwrap_or(1))
    } else if let Some(n) = tag.strip_prefix("UNVERIFIED") {
        Verdict::Issues(match n {
            "" => 1,
            n if n.starts_with(char::is_whitespace) => n.trim().parse().ok()?,
            _ => return None,
        })
    } else if tag == "REWORK" {
        Verdict::Rework
    } else {
        return None;
    };
    Some((verdict, summary.trim()))
}

/// 审阅结论的判断，来自结论第一行的标记（见 `DEFAULT_REVIEW_PROMPT`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// `[PASS]`：没有必须修改的问题。
    Pass,
    /// `[ISSUES n]`: n issues that must be fixed. Also `[UNVERIFIED n]`: n issues that may block but the reviewer
    /// couldn't verify; they still need a check, so they count like issues and are never taken for a pass.
    Issues(u32),
    /// `[REWORK]`: the approach itself is wrong; fixing the findings one by one would make it worse. The owner decides.
    Rework,
    /// 没有标记（自定义提示词或模型没有照做）。
    Unknown,
}

impl Verdict {
    /// How events, the desktop and phones name it: `pass`, `issues`, `rework` or `unknown`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Issues(_) => "issues",
            Self::Rework => "rework",
            Self::Unknown => "unknown",
        }
    }

    /// The number of P0 issues it counts, or of unverified possible blockers for `[UNVERIFIED n]`.
    pub fn issues(self) -> u32 {
        match self {
            Self::Issues(n) => n,
            _ => 0,
        }
    }
}

impl Review {
    /// 刚结束的一次审阅：读出逐条问题，轮次由 [`Task::push_review`] 定。
    pub fn new(finished_at: u64, ok: bool, output: String) -> Self {
        let findings = if ok { parse_findings(&output) } else { Vec::new() };
        Self {
            finished_at,
            ok,
            output,
            round: 0,
            reviewer: None,
            self_review: false,
            reason: None,
            focus: None,
            findings,
            commit: None,
            base: None,
            overstepped: Vec::new(),
        }
    }

    /// The base this round compared with, when it is not `base` (the task's now). Older rounds without one count as
    /// for the task's base.
    pub fn other_base(&self, base: &str) -> Option<&str> {
        self.base.as_deref().filter(|b| *b != base)
    }

    /// 带判断标记的那一行；有的 Agent 在结论前先说一句"我先看看"，所以不只看第一行。没有标记时取第一行。
    fn first_line(&self) -> &str {
        let mut lines = self.output.lines().map(str::trim).filter(|l| !l.is_empty());
        let first = lines.clone().next().unwrap_or("");
        lines.find(|l| marker(l).is_some()).unwrap_or(first)
    }

    /// 第一行开头的标记和剩下的摘要。
    fn parse(&self) -> (Verdict, &str) {
        let line = self.first_line();
        marker(line).unwrap_or((Verdict::Unknown, line))
    }

    /// The conclusion's first line without its verdict marker, as the summary.
    /// A pass from a reviewer found to have changed files is no pass: the summary is what it did instead.
    pub fn summary(&self) -> &str {
        match (self.parse(), self.overstepped.first()) {
            ((Verdict::Pass, _), Some(overstepped)) => overstepped,
            ((_, summary), _) => summary,
        }
    }

    /// Unknown for a pass from a reviewer found to have changed files (`overstepped`): it may have reviewed code it
    /// changed itself, so the user judges.
    pub fn verdict(&self) -> Verdict {
        match self.parse().0 {
            _ if !self.ok => Verdict::Unknown,
            Verdict::Pass if !self.overstepped.is_empty() => Verdict::Unknown,
            verdict => verdict,
        }
    }
}

impl Task {
    /// 留几轮之前的审阅。
    pub const KEEP_REVIEWS: usize = 10;

    /// Where the task's agents and terminals run: the folder of a multi-repo task, else its worktree.
    pub fn folder(&self) -> &Path {
        self.root.as_deref().unwrap_or(&self.worktree)
    }

    /// Whether the task changes more than one repository.
    pub fn spans_repos(&self) -> bool {
        !self.companions.is_empty()
    }

    /// Every git checkout of the task, the main one first; none for a task run right in a folder.
    pub fn checkouts(&self) -> Vec<CheckoutRef<'_>> {
        if self.in_place {
            return Vec::new();
        }
        let main_name = self.root.as_ref().and_then(|_| self.worktree.file_name()).and_then(|n| n.to_str());
        let main = CheckoutRef {
            name: main_name,
            repo: self.repo.as_deref(),
            branch: &self.branch,
            base: &self.base,
            worktree: &self.worktree,
        };
        std::iter::once(main)
            .chain(self.companions.iter().map(|c| CheckoutRef {
                name: Some(&c.name),
                repo: Some(&c.repo),
                branch: &c.branch,
                base: &c.base,
                worktree: &c.worktree,
            }))
            .collect()
    }

    /// Puts a new round in place; the one before goes to `earlier_reviews`.
    pub fn push_review(&mut self, mut review: Review) {
        let last_round = self.review.as_ref().map_or(0, |r| r.round.max(1));
        review.round = last_round + 1;
        if let Some(old) = self.review.take() {
            self.keep_earlier(old);
        }
        self.review = Some(review);
    }

    /// The task works right on a branch with no other to go into (the default one): its base is the commit it started
    /// at (`duolo_git::base_for_branch`), until the user picks a branch.
    pub fn base_is_commit(&self) -> bool {
        let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        self.existing_branch && self.base.len() >= 10 && self.base.bytes().all(hex)
    }

    /// Before the base changes: rounds from before `Review::base` was recorded get the base they had (the task's,
    /// which couldn't change then), so they read as for another base afterwards.
    pub fn mark_review_bases(&mut self) {
        for review in self.review.iter_mut().chain(&mut self.earlier_reviews) {
            review.base.get_or_insert_with(|| self.base.clone());
        }
    }

    fn keep_earlier(&mut self, review: Review) {
        self.earlier_reviews.push(review);
        let extra = self.earlier_reviews.len().saturating_sub(Self::KEEP_REVIEWS);
        self.earlier_reviews.drain(..extra);
    }

    /// 最近一次审阅里编号为 `id` 的问题。
    pub fn finding_mut(&mut self, id: u32) -> Result<&mut Finding, crate::UserError> {
        let review = self.review.as_mut().ok_or(crate::UserError::NoReview)?;
        review.findings.iter_mut().find(|f| f.id == id).ok_or(crate::UserError::FindingNotFound { item: id })
    }

    pub fn agent(&self, id: u32) -> Option<&AgentSpec> {
        self.agents.iter().find(|a| a.id == id)
    }

    pub fn agent_mut(&mut self, id: u32) -> Option<&mut AgentSpec> {
        self.agents.iter_mut().find(|a| a.id == id)
    }

    pub fn agent_with_role(&self, role: AgentRole) -> Option<&AgentSpec> {
        self.agents.iter().find(|a| a.role == role)
    }

    pub fn next_agent_id(&self) -> u32 {
        self.agents.iter().chain(&self.retired).map(|a| a.id + 1).max().unwrap_or(0)
    }

    pub fn key(&self, agent: u32) -> AgentKey {
        AgentKey { task: self.id, agent }
    }
}

/// 持久化到 `state.json` 的全部内容。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct State {
    #[serde(default = "State::first_task_id")]
    pub next_task_id: u64,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub automations: Vec<Automation>,
    #[serde(default = "State::first_task_id")]
    pub next_automation_id: u64,
    /// 专门放"不针对哪个项目"的定时任务所建任务的项目（第一次用时在 `~/DuoloProjects/Automations` 建）。
    #[serde(default)]
    pub automations_project: Option<ProjectId>,
    /// The project of quick tasks, made without choosing a project (`~/DuoloProjects/Scratch`, made on first use,
    /// never a git repository): each task runs in a folder of its own inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratch_project: Option<ProjectId>,
    /// 调度 bot 的任务和它所在的项目（第一次打开时在 `~/DuoloProjects/Dispatch` 建）。
    /// 这个项目不在侧边栏的项目列表里，bot 置顶显示。
    #[serde(default)]
    pub bot: Option<TaskId>,
    #[serde(default)]
    pub bot_project: Option<ProjectId>,
    /// bot 拆出来的方案，新的在后。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<crate::dispatch::Plan>,
    #[serde(default = "State::first_task_id")]
    pub next_plan_id: u64,
    /// 上次把定时任务的结果汇总给 bot 的时间（Unix 秒，见 `duolo_engine::automation`）。
    #[serde(default)]
    pub automation_digest_at: Option<u64>,
    /// Patrol results (see `duolo_engine::patrol`).
    #[serde(default)]
    pub patrol: crate::dispatch::PatrolState,
    /// Times and conditions the bot asked to be woken up at (see `duolo_engine::wake`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bot_wakes: Vec<crate::dispatch::BotWake>,
    #[serde(default = "State::first_task_id")]
    pub next_wake_id: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            next_task_id: Self::first_task_id(),
            projects: Vec::new(),
            tasks: Vec::new(),
            automations: Vec::new(),
            next_automation_id: Self::first_task_id(),
            automations_project: None,
            scratch_project: None,
            bot: None,
            bot_project: None,
            plans: Vec::new(),
            next_plan_id: Self::first_task_id(),
            automation_digest_at: None,
            patrol: Default::default(),
            bot_wakes: Vec::new(),
            next_wake_id: Self::first_task_id(),
        }
    }
}

impl State {
    fn first_task_id() -> u64 {
        1
    }

    pub fn automation(&self, id: AutomationId) -> Option<&Automation> {
        self.automations.iter().find(|a| a.id == id)
    }

    pub fn automation_mut(&mut self, id: AutomationId) -> Option<&mut Automation> {
        self.automations.iter_mut().find(|a| a.id == id)
    }

    pub fn allocate_automation_id(&mut self) -> AutomationId {
        let id = AutomationId(self.next_automation_id);
        self.next_automation_id += 1;
        id
    }

    pub fn project(&self, id: &ProjectId) -> Option<&Project> {
        self.projects.iter().find(|p| &p.id == id)
    }

    pub fn project_mut(&mut self, id: &ProjectId) -> Option<&mut Project> {
        self.projects.iter_mut().find(|p| &p.id == id)
    }

    pub fn task(&self, id: TaskId) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    pub fn plan(&self, id: crate::dispatch::PlanId) -> Option<&crate::dispatch::Plan> {
        self.plans.iter().find(|p| p.id == id)
    }

    pub fn plan_mut(&mut self, id: crate::dispatch::PlanId) -> Option<&mut crate::dispatch::Plan> {
        self.plans.iter_mut().find(|p| p.id == id)
    }

    /// 调度 bot 的任务，还在的话。
    pub fn bot_task(&self) -> Option<&Task> {
        self.bot.and_then(|id| self.task(id))
    }

    pub fn task_mut(&mut self, id: TaskId) -> Option<&mut Task> {
        self.tasks.iter_mut().find(|t| t.id == id)
    }

    pub fn tasks_of<'a>(&'a self, project: &'a ProjectId) -> impl Iterator<Item = &'a Task> + 'a {
        self.tasks.iter().filter(move |t| &t.project == project)
    }

    pub fn allocate_task_id(&mut self) -> TaskId {
        let id = TaskId(self.next_task_id);
        self.next_task_id += 1;
        id
    }

    /// 为仓库目录名生成一个不冲突的项目 id。
    pub fn unique_project_id(&self, base: &str) -> ProjectId {
        let base = if base.is_empty() { "project" } else { base };
        let taken = |id: &str| self.projects.iter().any(|p| p.id.0 == id);
        if !taken(base) {
            return ProjectId(base.to_string());
        }
        (2..).map(|n| format!("{base}-{n}")).find(|id| !taken(id)).map(ProjectId).expect("a free suffix always exists")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_ids_do_not_collide() {
        let mut state = State::default();
        state.projects.push(Project {
            id: ProjectId("shop".into()),
            name: "shop".into(),
            root: "/a/shop".into(),
            setup: None,
            databases: vec![],
            plugin_grants: Default::default(),
            extra_repos: Vec::new(),
            repo_bases: Default::default(),
        });
        assert_eq!(state.unique_project_id("shop").0, "shop-2");
        assert_eq!(state.unique_project_id("api").0, "api");
    }

    /// 初始化命令：旧的 state.json 里没有这两个字段，读出来是不运行；设了的存下来再读回来不变。
    #[test]
    fn setup_command_is_optional_and_persists() {
        let old = r#"{"projects":[{"id":"shop","name":"shop","root":"/a/shop"}],
            "tasks":[{"id":1,"project":"shop","title":"t","prompt":"","branch":"b","base":"main",
            "worktree":"/w","created_at":0,"agents":[{"id":0,"kind":"shell","role":"shell"}]}]}"#;
        let mut state: State = serde_json::from_str(old).unwrap();
        assert_eq!(state.projects[0].setup, None);
        assert!(!state.tasks[0].agents[0].setup);

        state.projects[0].setup = Some("pnpm install".into());
        state.tasks[0].agents[0].setup = true;
        let again: State = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(again.projects[0].setup.as_deref(), Some("pnpm install"));
        assert!(again.tasks[0].agents[0].setup);
    }

    #[test]
    fn task_ids_increase() {
        let mut state = State::default();
        assert_eq!(state.allocate_task_id(), TaskId(1));
        assert_eq!(state.allocate_task_id(), TaskId(2));
    }

    #[test]
    fn fallback_names() {
        assert_eq!(AgentKind("aider".into()).fallback_name(), "Aider");
        assert_eq!(AgentKind(String::new()).fallback_name(), "");
    }

    #[test]
    fn review_verdict() {
        let review = |output: &str| Review::new(0, true, output.into());
        assert_eq!(review("[PASS] No issues found\n").verdict(), Verdict::Pass);
        assert_eq!(review("[PASS] No issues found").summary(), "No issues found");
        let r = review("\n[ISSUES 2] 2 critical issues, 3 suggestions\n- a");
        assert_eq!(r.verdict(), Verdict::Issues(2));
        assert_eq!(r.summary(), "2 critical issues, 3 suggestions");
        let chatty = review("I'll start by reading the review file.\n[ISSUES 1] 1 critical issue\n- a");
        assert_eq!((chatty.verdict(), chatty.summary()), (Verdict::Issues(1), "1 critical issue"), "前面多说了一句");
        let rework = review("[REWORK] The approach doesn't fit\n1. [P0] a.rs:1 — x");
        assert_eq!(
            (rework.verdict(), rework.summary(), rework.verdict().code()),
            (Verdict::Rework, "The approach doesn't fit", "rework")
        );
        assert_eq!(review("Looks good").verdict(), Verdict::Unknown);
        let mut overstepped = review("[PASS] No issues found\n");
        overstepped.overstepped = vec!["Changed a.rs".into()];
        assert_eq!((overstepped.verdict(), overstepped.summary()), (Verdict::Unknown, "Changed a.rs"), "no pass");
        overstepped.output = "[ISSUES 1] 1 P0\n".into();
        assert_eq!((overstepped.verdict(), overstepped.summary()), (Verdict::Issues(1), "1 P0"));
        assert_eq!(review("Looks good").summary(), "Looks good");
        let failed = Review::new(0, false, "[PASS] x".into());
        assert_eq!(failed.verdict(), Verdict::Unknown);
    }

    #[test]
    fn unverified_blocker_is_not_a_pass() {
        let output = "Reading the diff first.\n[UNVERIFIED 1] May not build; run cargo build to confirm\n\
            1. [P1] src/a.rs:3 — unverified: calls a removed fn; run cargo build to confirm";
        let r = Review::new(0, true, output.into());
        assert_eq!((r.verdict(), r.summary()), (Verdict::Issues(1), "May not build; run cargo build to confirm"));
        assert_eq!(r.findings.len(), 1);
        assert_eq!(r.findings[0].severity, Severity::Suggestion);
        assert!(r.findings[0].unverified() && r.findings[0].blocking(), "goes back by default to be checked");
        assert_eq!(Review::new(0, true, "[REWORK again] x".into()).verdict(), Verdict::Unknown, "REWORK is exact");
        let findings = parse_findings(
            "1. [P1] a.rs:1 — (Unverified) may leak\n2. [P1] the input is unverified\n3. [P2] unverified: naming",
        );
        let got: Vec<_> = findings.iter().map(|f| (f.unverified(), f.blocking())).collect();
        assert_eq!(got, [(true, true), (false, false), (true, false)]);
        assert_eq!(Review::new(0, true, "[unverified] may not build".into()).verdict(), Verdict::Issues(1));
    }

    #[test]
    fn unverified_heading_is_not_a_verdict() {
        let r = Review::new(0, true, "[Unverified assumptions]\n- the cache is warm\n[PASS] No issues found".into());
        assert_eq!((r.verdict(), r.summary()), (Verdict::Pass, "No issues found"));
        for line in ["[Unverified assumptions] a", "[UNVERIFIEDX] a", "[UNVERIFIED2] a", "[UNVERIFIED two] a"] {
            assert_eq!(Review::new(0, true, line.into()).verdict(), Verdict::Unknown, "{line}");
        }
        assert_eq!(Review::new(0, true, "[ unverified 3 ] a".into()).verdict(), Verdict::Issues(3));
    }

    #[test]
    fn findings_are_read_from_numbered_lines() {
        let output = "[ISSUES 1] 1 critical issue\n\
            1. [critical] `src/order.rs:42` — amounts use floats; use integer cents\n\
            2) [Suggestion] split createSubscription(): it is 180 lines\n\
            - 3. [style] web/a.ts - trailing comma\n\
            Some closing words.\n\
            4. [nit] ignored\n\
            5. [P0] src/pay.rs:7 — charges twice on retry\n\
            6. [p1] a rare case\n\
            7. [P2] naming";
        let found = parse_findings(output);
        let got: Vec<_> = found.iter().map(|f| (f.id, f.severity, f.location.as_deref(), f.text.as_str())).collect();
        assert_eq!(
            got,
            [
                (1, Severity::Critical, Some("src/order.rs:42"), "amounts use floats; use integer cents"),
                (2, Severity::Suggestion, None, "split createSubscription(): it is 180 lines"),
                (3, Severity::Style, Some("web/a.ts"), "trailing comma"),
                (5, Severity::Critical, Some("src/pay.rs:7"), "charges twice on retry"),
                (6, Severity::Suggestion, None, "a rare case"),
                (7, Severity::Style, None, "naming"),
            ]
        );
        assert_eq!(found[3].severity.priority(), "P0");
        assert!(Review::new(0, false, output.into()).findings.is_empty(), "失败的审阅没有问题列表");
    }

    #[test]
    fn rounds_count_up_and_old_reviews_are_kept() {
        let old = r#"{"id":1,"project":"shop","title":"t","prompt":"p","branch":"b","base":"main",
            "worktree":"/w","created_at":0,"agents":[],"review":{"finished_at":1,"ok":true,"output":"[PASS] x"}}"#;
        let mut task: Task = serde_json::from_str(old).unwrap();
        assert_eq!(task.review.as_ref().unwrap().round, 0, "旧数据没有轮次");
        task.push_review(Review::new(2, true, "1. [critical] a.rs:1 — x".into()));
        assert_eq!((task.review.as_ref().unwrap().round, task.earlier_reviews.len()), (2, 1));
        for at in 0..20 {
            task.push_review(Review::new(at, true, String::new()));
        }
        assert_eq!(task.earlier_reviews.len(), Task::KEEP_REVIEWS);
        assert_eq!(task.review.as_ref().unwrap().round, 22);
    }

    /// Before the base changes, rounds saved without a base are marked with the one they had, so they read as for
    /// another base afterwards; the current round stays current.
    #[test]
    fn rounds_without_a_base_get_the_one_they_had() {
        let old = r#"{"id":1,"project":"shop","title":"t","prompt":"p","branch":"b","base":"main",
            "worktree":"/w","created_at":0,"agents":[],"review":{"finished_at":1,"ok":true,"output":"[PASS] x","round":1}}"#;
        let mut task: Task = serde_json::from_str(old).unwrap();
        task.mark_review_bases();
        task.base = "release".into();
        let review = task.review.as_ref().unwrap();
        assert_eq!(review.other_base(&task.base), Some("main"));
        assert_eq!(review.other_base("main"), None);
    }

    #[test]
    fn a_finding_is_settled_when_fixed_or_accepted() {
        let mut task: Task = serde_json::from_str(
            r#"{"id":1,"project":"shop","title":"t","prompt":"p","branch":"b","base":"main","worktree":"/w","created_at":0,"agents":[]}"#,
        )
        .unwrap();
        assert_eq!(task.finding_mut(1).unwrap_err(), crate::UserError::NoReview);
        task.push_review(Review::new(0, true, "1. [critical] a.rs:1 — x\n2. [suggestion] y".into()));
        assert_eq!(task.finding_mut(3).unwrap_err(), crate::UserError::FindingNotFound { item: 3 });
        let reply = |fixed| Some(FindingReply { fixed, note: String::new(), at: 0 });
        task.finding_mut(1).unwrap().reply = reply(true);
        task.finding_mut(2).unwrap().reply = reply(false);
        let open: Vec<bool> = task.review.as_ref().unwrap().findings.iter().map(Finding::open).collect();
        assert_eq!(open, [false, true], "不改的要等你决定");
        task.finding_mut(2).unwrap().decision = Some(Decision::Accepted);
        assert!(!task.review.as_ref().unwrap().findings[1].open());
    }

    #[test]
    fn old_tasks_have_no_issue() {
        let old = r#"{"id":1,"project":"shop","title":"t","prompt":"p","branch":"b","base":"main",
            "worktree":"/w","created_at":0,"agents":[]}"#;
        let mut task: Task = serde_json::from_str(old).unwrap();
        assert_eq!(task.issue, None);
        task.issue = Some(IssueRef { number: 7, url: "https://github.com/a/b/issues/7".into(), title: "Bug".into() });
        let back: Task = serde_json::from_str(&serde_json::to_string(&task).unwrap()).unwrap();
        assert_eq!(back.issue, task.issue);
    }

    #[test]
    fn issue_branch_labels() {
        let r = |number, title: &str| IssueRef { number, url: String::new(), title: title.into() };
        assert_eq!(r(12, "Login loops on Safari").branch_label(), "issue-12-login-loops-on-safari");
        assert_eq!(r(5, "登录").branch_label(), "issue-5");
        assert_eq!(r(6, "Task list").branch_label(), "issue-6-task-list");
    }
}
