// 后端命令的类型化封装。类型与 crates/duolo-host/src/view.rs 保持一致。

import { Channel } from "@tauri-apps/api/core";
import { attachRemote, historyOn, hostCall, merge, remoteTask, route, sameHost, setHostMode, taskOn } from "./hosts";
import { invoke as invokeLocal } from "./invoke";

/** A host command on the host `task` runs on: a remote one's, or this computer's without a remote task. */
function onHostOf<T>(task: number | undefined, cmd: string, args: Record<string, unknown>): Promise<T> {
  const on = task === undefined ? null : taskOn(task);
  return on ? hostCall<T>(on.host, cmd, args) : invokeLocal<T>(cmd, args);
}

/** A host command on `host`, or on this computer without one. */
function onHost<T>(host: string | undefined, cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  return host ? hostCall<T>(host, cmd, args) : invokeLocal<T>(cmd, args);
}

/** Every command goes through here: one for a remote task or project goes to its host (`hosts.ts`). */
function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return (route(cmd, args) as Promise<T> | null) ?? invokeLocal<T>(cmd, args);
}

export type Status = "not_started" | "running" | "needs_input" | "idle" | "exited" | "failed";

/** 任务在列表上的状态：写代码的 Agent 和审阅合在一起，由后端算好（duolo-core/src/wire.rs 的 TaskState），和手机端一致。 */
export type TaskState =
  | "needs_you"
  | "issues"
  | "review_failed"
  | "crashed"
  | "writing"
  | "reviewing"
  | "passed"
  | "reviewed"
  | "written"
  | "ended"
  | "not_started";
export type Role = "writer" | "reviewer" | "shell";

export interface Agent {
  id: number;
  kind: string;
  name: string;
  role: Role;
  status: Status;
  /** 当前进程的编号，变化时要重新订阅输出。 */
  session: number | null;
  /** 在哪里运行：它自己的命令行，或者 Duolo 画的对话。 */
  surface: Surface;
  /** It can switch between its terminal and chat mode (an agent that runs only in chat mode can't). */
  chat: boolean;
  /** 聊天模式下正在写的话、在想、在用的工具（还没记成事件）。 */
  draft: Draft | null;
  /** 运行项目初始化命令的终端。 */
  setup: boolean;
  /** 初始化命令还没运行。 */
  setupPending: boolean;
  /** Its exit code when it quit right after starting: it most likely could not start. */
  earlyExit: number | null;
  /** 聊天模式下出错的原因（Agent 自己说的）。 */
  error: string | null;
  /** Chat mode was refused until the user signs in: the ways the agent offers. Left out when none (or from an older host). */
  logins?: AgentLogin[];
  /** Chat mode stopped because it could not pick its earlier session up (`chatNewSession` starts another). */
  sessionLost?: boolean;
  /** How many messages are queued in Duolo waiting to be delivered to this agent. */
  queuedMessages?: number;
  /** Some of them don't go by themselves: held since the user stopped the agent in chat mode. */
  queuedHeld?: boolean;
  /** Chat mode: the user's messages it has not read yet, in the order they go. Left out when none (or from an older host). */
  waiting?: WaitingMessage[];
  /** Chat mode: how full its context is. Left out until it said so. */
  context?: ContextUse;
  /** Chat mode: what it runs beside its turn. Left out when nothing does. */
  background?: BackgroundTask[];
  /** The terminal input box may hold something Duolo didn't send; the next message goes after it. */
  inputHeld?: boolean;
  /** A paired phone shows this terminal and may type into it. */
  phoneWatching?: boolean;
  /** That phone shows the terminal at its own size: narrower here until the user types here. */
  phoneFitted?: boolean;
  /** A browser (`duolo serve --web`) shows this terminal at its own size. */
  browserFitted?: boolean;
}

/** A message in chat mode the agent has not read yet. */
export interface WaitingMessage {
  id: number;
  text: string;
  images: Image[];
  /** It can still be taken back. */
  removable: boolean;
  /** Its place among those waiting can still change: the agent was not handed it. */
  movable: boolean;
  /** The user stopped the agent: it goes when the user sends it, or writes something else. */
  held: boolean;
}

/** A way a chat-mode agent offers to sign in (names and descriptions in its own words). */
export interface AgentLogin {
  id: string;
  name: string;
  description: string;
  /** Run in a terminal (`setupStart` with `chatLogin`); else the agent does it (`chatSignIn`). */
  terminal: boolean;
}

export type Surface = "terminal" | "chat";

/** Agent 不问你能做多少事：按它自己的设置、什么都先问、改文件不问、它自己判断、什么都不问。 */
export type Permission = "own" | "ask" | "edits" | "auto" | "full";

/** 设置里的权限，和每种 Agent（插件 id）多带的参数、环境变量。 */
export interface LaunchSettings {
  /** 所有 Agent 的权限。 */
  permission: Permission;
  /** 单独设了的 Agent。 */
  agentPermissions: Record<string, Permission>;
  /** 在终端里启动时多带的参数，照用户写的原样。 */
  agentArgs: Record<string, string>;
  agentEnv: Record<string, Record<string, string>>;
}

/** How full an agent's context is, in tokens. `window`: how many fit, 0 when not known. */
export interface ContextUse {
  tokens: number;
  window: number;
}

/** A subagent or a command the agent runs beside its turn. */
export interface BackgroundTask {
  id: string;
  /** The call that started it, for `toolDetail`. */
  call: string;
  name: string;
  command: boolean;
  doing: string;
  tools: number;
  /** Unix ms. */
  startedAt: number;
  stoppable: boolean;
}

/** A command or skill the agent takes at the start of a message; `name` has its sign (`/` or `$`). */
export interface ChatCommand {
  name: string;
  description: string;
  hint: string;
}

/** What a tool call was given and gave back (crates/duolo-chat/src/detail.rs). */
export interface ToolDetail {
  id: string;
  input: string;
  output: string;
  files: { path: string; patch: string }[];
  steps: { tool: string; target: string }[];
  failed: boolean;
}

/** A message of the user's the chat can go back to before; `files`: the task's files can go back too. */
export interface RewindPoint {
  seq: number;
  files: boolean;
}

export interface Draft {
  text: string;
  thinking: boolean;
  /** The end of what it thinks, for agents that tell. */
  thought?: string;
  tool: string | null;
  target: string | null;
}

export interface Task {
  /** The remote host it runs on; absent for this computer. Added by `hosts.ts`. */
  host?: string;
  id: number;
  title: string;
  prompt: string;
  /** 还没有需求、也没改过名的空白任务。 */
  untitled: boolean;
  branch: string;
  base: string;
  worktree: string;
  createdAt: number;
  agents: Agent[];
  /** 审阅用的 Agent。 */
  reviewer: { kind: string; name: string };
  canSelfReview?: boolean;
  /** 改的是项目里的哪个仓库（相对项目文件夹）；项目本身就是仓库时为空。 */
  repo: string;
  /** A multi-repo task's checkouts, the main one first (folder name in the task's folder); none for one repository. */
  checkouts?: Checkout[];
  /** 正在后台审阅时的开始时间（Unix 秒）。 */
  reviewingSince: number | null;
  /** Whether the running review only reads; null before that is known, missing from older hosts. */
  reviewingReadOnly?: boolean | null;
  /** The base branch the running review compares with; the task's base may have changed since it started. */
  reviewingBase: string | null;
  /** What the running review's reviewer did lately (what it said, the files it read), oldest first. */
  reviewProgress: string[];
  reviewPreview?: Finding[];
  review: Review | null;
  /** 之前几轮的审阅，新的在前。 */
  earlierReviews: Review[];
  state: TaskState;
  /** 换回来时能接着原来会话的 Agent。 */
  resumable: string[];
  /** 从哪个任务分出来的。 */
  forkedFrom: number | null;
  /** 由哪个定时任务自动建的。 */
  automation: number | null;
  /** 从哪个 GitHub issue 建的。 */
  issue: IssueRef | null;
  /** 这个任务自己选的权限；没选过时为 null，按设置。 */
  permission: Permission | null;
  /** 直接在项目文件夹里运行（没有用 git）：没有分支，看改动、审阅、合并、分出新任务都用不了。 */
  inPlace: boolean;
  /** It works right on a branch that was there before it; absent from an older host. */
  existingBranch?: boolean;
  /** How many resources of each plugin the task may use (plugin id → count), for the toolbar's `task.grants`. */
  grants: Record<string, number>;
  /** 最近一次记下的改动统计（不现跑 git）；还没改过时为 null。 */
  diff: Diff | null;
  /** 调度 bot 按哪份方案建的。 */
  plan: number | null;
  /** 最后一句对话。Duolo Bot 那一行的第二行用。 */
  last: string;
  /** 在等你选的提示（状态是等你时才有）：在和 bot 的对话里直接回答。 */
  waiting: Waiting | null;
  /** 额度用完换账号时上下文太大，现在写代码的是新开的会话：顶部提示一句，可以改为接回原会话。 */
  freshSession: FreshSession | null;
  /** How its agent fares with its accounts, said at the top of the task (docs/design/task-accounts.md). */
  accountNote: AccountNote | null;
  /** The account chosen for this task's writer (`AgentAccount.id`): only it is used. null: the one chosen for the agent. */
  account: string | null;
  /** The running writer's account, including "" for the system default. */
  startedAccount?: string;
  /** A model explicitly selected for the task, even before its writer starts. */
  model?: string;
  /** Present when the host supports changing the writer's model on this surface. */
  modelControls?: {
    account: string | null;
    live: boolean;
    /** Changing it also makes it the agent's default for new sessions. */
    savesDefault?: boolean;
    /** The running terminal's model, and its reasoning level, are chosen in the agent's own menus (`openModelMenu`). */
    modelMenu?: boolean;
    effortMenu?: boolean;
    supportsEffort: boolean;
    effort: string | null;
    defaultModel?: string | null;
    defaultEffort?: string | null;
    /** What the running agent really works with, as it says itself: the model's full id, and the level. */
    modelInUse?: string;
    effortInUse?: string;
  };
  /** The writer was last started without the model chosen for the task, on its own default: said at the top until closed. */
  modelNote: ModelNote | null;
}

/** An agent (plugin id) started without the model chosen for its task; `seq`: the event, remembered when closed. */
export interface ModelNote {
  seq: number;
  agent: string;
  model: string;
}

/**
 * The task's agent and its accounts, as `view.rs` `AccountNoteView` says it: waiting for usage to come back (`until`:
 * Unix ms when known; `choose`: no account is left it may go on with by itself), couldn't start after switching, or went on with another account. Agents by plugin id,
 * accounts by folder (empty for the default one).
 */
export type AccountNote =
  /** `signedOut`: the sign-in of its account expired, and the others ran out. Not said by an older host. */
  | { kind: "waiting"; seq: number; agent: string; until: number | null; choose?: boolean; signedOut?: boolean }
  | { kind: "failed"; seq: number; agent: string; to: string }
  /**
   * `apart`: in a new session, as the new account can't open the old one's conversations. `signedOut`: `from` didn't run
   * out, its sign-in expired. An older host says neither.
   */
  | { kind: "switched"; seq: number; agent: string; from: string; to: string; apart?: boolean; signedOut?: boolean };

/** 换账号时开的新会话：事件编号（关掉提示时按它记住）、原来会话的上下文和模型窗口（token）。 */
export interface FreshSession {
  seq: number;
  tokens: number;
  window: number;
}

/** 写代码的 Agent 在等你选：提示的事件编号（回答时带上）、问题、说明和选项。 */
export interface Waiting {
  seq: number;
  question: string;
  detail: string;
  options: string[];
  /** A form instead of options: answered with `answer_form`. */
  questions: Question[];
}

/** One question of a form an agent asks in chat mode (`Question` in crates/duolo-core/src/event.rs). */
export interface Question {
  header: string;
  question: string;
  options: { label: string; description: string }[];
  /** Any number of options may be picked; otherwise one. */
  multi: boolean;
  /** The user may answer in their own words. */
  other: boolean;
  /** What the user writes is a secret: not shown as it is typed. */
  secret: boolean;
  textInput?: { multiline: boolean; prefill: string; placeholder: string };
}

/** The answer to one `Question`: the options picked (from 0) and the user's own words. */
export interface FormAnswer {
  picked?: number[];
  text?: string;
}

/** 任务来源的 GitHub issue。 */
export interface IssueRef {
  number: number;
  url: string;
  title: string;
}

/** 新建任务面板里列出的 issue。 */
export interface IssueSummary {
  number: number;
  title: string;
  url: string;
  author: string;
  labels: string[];
  /** ISO 8601。 */
  updatedAt: string;
}

/** 选中的 issue：拼好的需求，和分支名里 issue 的那一段（`issue-123-fix-login`）。 */
export interface IssueDraft {
  issue: IssueRef;
  prompt: string;
  branchLabel: string;
}

export interface Review {
  finishedAt: number;
  ok: boolean;
  /** 审阅结论的判断：通过、有 P0 问题、做法本身要重新考虑、没有标记。 */
  verdict: "pass" | "issues" | "rework" | "unknown";
  /** P0 问题数（verdict 为 issues 时）。 */
  issues: number;
  /** 结论第一行。 */
  summary: string;
  output: string;
  /** 第几轮，从 1 开始。 */
  round: number;
  /** 谁审的；旧数据里没有。 */
  reviewer: { kind: string; name: string } | null;
  selfReview?: boolean;
  /** 为什么审（调度或命令行发起时说明的）。 */
  reason: string | null;
  /** What the user asked the reviewer to look at (from a phone). */
  focus: string | null;
  /** 逐条问题；结论没照格式写时为空，只看整段结论。 */
  findings: Finding[];
  /** The base branch this round compared with, when the task has been based on another since: its verdict is not
   * about the current change. */
  staleBase: string | null;
  /** What a reviewer that isn't read-only was found to have done though told not to. */
  overstepped: string[];
}

/** 调度 bot 拆出来、等你批准的方案。 */
export interface Plan {
  id: number;
  title: string;
  /** Unix 毫秒，按它插进和 bot 的对话。 */
  createdAt: number;
  items: PlanItem[];
  /** 新建、删除的定时任务。 */
  automations: PlanAutomation[];
  /** Generic actions (clean, archive…), after tasks and automations. */
  actions: PlanAction[];
  /** Actions the bot ran on its own under the settings, not a plan waiting for approval. */
  direct: boolean;
  /** Started without approval because the autonomy level allowed it. */
  auto?: boolean;
  /** 几个任务之间先定好的接口。 */
  agreement: string | null;
  /** 可能冲突的地方和谁来解决。 */
  conflicts: string[];
  status: "proposed" | "approved" | "discarded";
  decidedAt: number | null;
}

export interface PlanItem {
  title: string;
  prompt: string;
  project: string | null;
  /** 接着做的已有任务。 */
  task: number | null;
  writer: { kind: string; name: string };
  reviewer: { kind: string; name: string };
  /** 写完要不要审。 */
  review: boolean;
  reviewNote: string | null;
  /** 预计会改的文件。 */
  files: string[];
  /** The repositories a new task changes, the main one first; absent for one. */
  repos?: string[];
  /** 批准后建好的任务。 */
  created: number | null;
  /** Unticked when approved. */
  skipped: boolean;
}

/** How risky something the bot does is; with the autonomy level it decides whether it needs your approval. */
export type Risk = "read" | "reversible" | "hard" | "external";

/** Each risk level's name (locale keys). */
export const RISK_TEXT = {
  read: { name: "bot.risk.read" },
  reversible: { name: "bot.risk.reversible" },
  hard: { name: "bot.risk.hard" },
  external: { name: "bot.risk.external" },
} as const;

/** How much Duolo Bot does on its own (Settings → Duolo Bot); see docs/mobile-bot.md. */
export type Autonomy = "ask" | "auto" | "open";
export const AUTONOMY: Autonomy[] = ["ask", "auto", "open"];

/** One action in a plan: the title and detail the backend wrote, its risk, the bot's reason, and the outcome once run. */
export interface PlanAction {
  kind: string;
  title: string;
  detail: string;
  /** The task it concerns; clicking opens it. */
  task: number | null;
  /** null for an unknown action (the plugin that provided it is gone). */
  risk: Risk | null;
  reason: string | null;
  status: "done" | "failed" | "skipped" | null;
  note: string;
}

/** Duolo Bot's home (from the backend, already translated). */
export interface BotHome {
  groups: { id: string; title: string; entries: BotHomeEntry[] }[];
  /** Shortcuts: capability ids. */
  quick: string[];
  patrols: { id: string; title: string; body: string; enabled: boolean; summary: string | null; items: number }[];
  /** Whether to turn on patrols hasn't been asked yet. */
  askPatrols: boolean;
  /** Last patrol time, Unix seconds. */
  patrolledAt: number | null;
  /** Wake-ups the bot set for itself. */
  wakes: BotWake[];
}

/** The bot's question with its options; `at` (Unix milliseconds) tells one question from the next. */
export interface BotAsk {
  at: number;
  question: string;
  options: string[];
}

/** A wake-up the bot set (`duolo wake add`); `when` is already worded. */
export interface BotWake {
  id: number;
  message: string;
  when: string;
}

/** A capability on the home: picking it fills the input with `say`, or sends it to the bot when `send`. `icon` is a name from the shared icon set. */
export interface BotHomeEntry {
  id: string;
  icon: string;
  title: string;
  body: string;
  say: string;
  send: boolean;
}

/** 方案里的一个定时任务：新建，或者删除（`remove` 是它的编号，名字和时间表是它现在的）。 */
export interface PlanAutomation {
  remove: number | null;
  name: string;
  cron: string;
  prompt: string;
  /** 每次在哪个项目里新建任务（项目名）。 */
  project: string | null;
  /** 每次发进的已有任务。 */
  task: number | null;
  /** 接下来几次的时间（Unix 秒）。 */
  nextRuns: number[];
  /** 批准后建好的定时任务。 */
  created: number | null;
  /** Unticked when approved. */
  skipped: boolean;
}

export interface Finding {
  id: number;
  /** P0, P1 and P2, by their older names. */
  severity: "critical" | "suggestion" | "style";
  /** 文件和行号，例如 `src/order.rs:42`。 */
  location: string | null;
  text: string;
  /** 写代码的 Agent 的回应：改了，或者不改和理由。 */
  reply: { fixed: boolean; note: string; at: number } | null;
  /** 你对"不改"的决定。 */
  decision: "accepted" | "must_fix" | null;
  /** 还要处理：没改、也没有被同意不改。 */
  open: boolean;
  /** Handed to an agent to fix. */
  sent: boolean;
  /** Queued in Duolo waiting to be delivered to the agent. */
  queued?: boolean;
  /** Goes back to be fixed by default: P0, or an unverified possible blocker. */
  blocking: boolean;
  /** Looked at as it is now, the review closed on a phone: it no longer waits in Duolo Bot's list. */
  looked: boolean;
}

/** A session to resume (`session_history`). */
export interface HistoricalSession {
  id: string;
  title: string;
  /** Unix seconds. */
  updated: number;
  created: number;
  /** The user never said anything in it. */
  empty: boolean;
  /** The file it is kept in. */
  log: string | null;
  /** The agent's kind. */
  kind: string;
  /** The folder it works in. */
  folder: string;
  /** The project that folder is in; null: resuming adds one. */
  project: string | null;
  /** The folder inside that project's root; empty at the root. The whole path in a worktree of its repository that is
   * elsewhere. Absent from an older remote host. */
  inside?: string;
  /** The nested repository it works in. */
  repo: string | null;
  /** The task already resuming it. */
  task: number | null;
  /** The remote host it is on; absent on this computer. */
  host?: string;
}

export interface SessionHistory {
  /** Newest first. */
  sessions: HistoricalSession[];
  /** Only the newest were read: there are more. */
  more: boolean;
}

/** What can be moved over from Orca (`orca_scan`). */
export interface OrcaScan {
  projects: OrcaProject[];
  /** How many of its projects are on other computers, which are left out. */
  remote: number;
  /** Agents with accounts signed in to in Orca: the name and how many. */
  accounts: [string, number][];
  /** An agent goes on with the account Orca uses: something to do without any project. */
  switches: boolean;
  /** Agents whose sessions could not be read, by name. */
  failed: string[];
}

export interface OrcaProject {
  path: string;
  /** The folder it is, or would be, a project of. */
  root: string;
  name: string;
  /** The Duolo project it already is. */
  project: string | null;
  /** Why it can't be added: an error as a command's. */
  problem: { code: string } | null;
  /** The branch new tasks start from and the command they run first, as set in Orca. */
  base: string | null;
  setup: string | null;
  /** The setup command that isn't taken over: Orca asks first or skips it, or it only works there. */
  setup_left: string | null;
  /** The last session in each of its checkouts, newest first. */
  sessions: OrcaSession[];
}

export interface OrcaSession {
  id: string;
  title: string;
  /** Unix seconds. */
  updated: number;
  /** The agent's kind. */
  kind: string;
  folder: string;
  /** The task already resuming it. */
  task: number | null;
}

/** What was moved over (`orca_import`). */
export interface OrcaImported {
  projects: number;
  tasks: number;
  /** What could not be, by its folder, and the error. */
  failed: [string, unknown][];
}

/** One turn of a session's conversation (`session_preview`). */
export interface SessionTurn {
  user: boolean;
  text: string;
}

export interface Project {
  /** The remote host it is on (a WSL distro, `wsl:<name>`, or a server, `ssh:<name>`); absent for this computer. Added by `hosts.ts`. */
  host?: string;
  id: string;
  name: string;
  root: string;
  /** 新任务的初始化命令；没设时为 null。 */
  setup: string | null;
  tasks: Task[];
}

/** 新任务会从项目里复制哪些被 git 忽略的文件。 */
export interface SetupPreview {
  /** 项目里的仓库有 `.worktreeinclude`，按它来；没有时复制 `.env`、`.env.*`。 */
  includeFile: boolean;
  /** 现在会复制的文件（相对项目文件夹）。 */
  files: string[];
}

/** 克隆的进度：哪一步、这一步的百分比，下载时还有已下载的大小和速度。 */
export interface CloneProgress {
  phase: "connecting" | "preparing" | "receiving" | "resolving" | "checkingOut";
  percent: number | null;
  detail: string;
}

/** 定时任务：按时间表交给 Agent 一个需求，每次在项目里新建任务，或者发进一个已有的任务。 */
export interface Automation {
  /** The remote host it runs on; absent for this computer. Added by `hosts.ts`. */
  host?: string;
  id: number;
  name: string;
  /** 在哪个项目（不针对哪个项目的是 `Snapshot.automationsProject`）。 */
  project: string;
  /** 发进这个任务接着对话；null 时每次新建任务。 */
  task: number | null;
  prompt: string;
  /** 写代码的 Agent；null 时用默认的。 */
  agent: string | null;
  base: string | null;
  /** 5 段 cron，按这台电脑的时区。 */
  cron: string;
  /** The account its tasks' writers use (`AgentAccount.id`); null: the one chosen for the agent. */
  account: string | null;
  enabled: boolean;
  /** 连续失败好几次被自动暂停的。 */
  autoPaused: boolean;
  /** 下一次（Unix 秒）；暂停了或时间表算不出来时为 null。 */
  nextRunAt: number | null;
  runRequested: boolean;
  /** 最近的执行，新的在前。 */
  runs: AutomationRun[];
}

export interface AutomationRun {
  scheduledFor: number;
  at: number;
  manual: boolean;
  outcome: "starting" | "started" | "skipped" | "failed";
  task: number | null;
  /** 跳过的原因（automation.skip.*）或失败的错误码（error.*）。 */
  code: string | null;
  /** 失败时填进错误文案的参数。 */
  params: Record<string, string>;
  /** 建的任务停下来后的结果：Agent 自己报告的（reported），或 Duolo 按状态记的。 */
  result: RunResult | null;
  /** Started a task but will get no result: the task was closed first, or a later run went into it. */
  stopped: boolean;
}

export interface RunResult {
  status: "ok" | "attention" | "failed" | "waiting";
  summary: string;
  /** Unix 秒。 */
  at: number;
  reported: boolean;
}

export interface AutomationInput {
  name: string;
  /** 每次在这个项目里新建任务；null 时不针对哪个项目。 */
  project: string | null;
  /** 发进这个任务接着对话。 */
  task: number | null;
  prompt: string;
  agent: string | null;
  base: string | null;
  cron: string;
  /** The account its tasks' writers use (`AgentAccount.id`); null: the one chosen for the agent. */
  account: string | null;
}

/** Toolbar buttons the user hid, and the order they put the movable ones in, by button id
 *  (`duolo_core::TaskToolbar`). */
export interface TaskToolbar {
  hidden: string[];
  order: string[];
}

/** How a server is reached (`duolo_ssh::Mode`). */
export type SshMode = "auto" | "builtin" | "system";

/** What connecting to a server asks the user (`duolo_ssh::Question`), as the `host-question` event. */
export interface HostQuestion {
  id: number;
  host: string;
  name: string;
  question: {
    /** `notice` takes no answer: the user has something to do meanwhile. */
    kind: "password" | "passphrase" | "code" | "hostKey" | "notice";
    /** An account, a key file, a fingerprint, or the server's own words. */
    detail: string;
    /** The answer may be shown while typed. */
    visible: boolean;
    /** The answer before was refused. */
    again: boolean;
  };
}

/** A WSL distro (`duolo_host::wsl::Distro`). */
export interface WslDistro {
  name: string;
  /** 1 or 2. */
  version: number;
  default: boolean;
}

/** WSL on this computer (`duolo_host::wsl::Detected`). */
export interface WslDetected {
  installed: boolean;
  distros: WslDistro[];
}

export interface Snapshot {
  projects: Project[];
  /** 项目按你最近动过的排（设置里选的）；否则按拖好的顺序，侧边栏可以拖动。 */
  projectsByRecent: boolean;
  /** 所有定时任务，按建的先后。 */
  automations: Automation[];
  /** 专门放"不针对哪个项目"的定时任务的项目。 */
  automationsProject: string | null;
  /** The project of quick tasks, once made: named and listed apart from the user's projects. */
  scratchProject?: string | null;
  /** 调度 bot 的任务（还没打开过调度时为 null）和它所在的项目（不在侧边栏的项目列表里）。 */
  bot: number | null;
  /** The dispatch bot is on (Settings → General): the sidebar shows its row. */
  dispatch: boolean;
  botProject: string | null;
  /** bot 拆出来的方案，按提出的先后。 */
  plans: Plan[];
  /** The bot asks you to pick one of a few options (mobile/contract/behavior.json, `botAsk`). */
  botAsk: BotAsk | null;
  running: number;
  needsInput: number;
}

export interface Check {
  kind: "git" | "agent" | "voice";
  /** Agent 的种类，其他检查为空。 */
  agent: string;
  /** 没安装时的安装命令（Agent 才有）。 */
  install: string;
  /** 显示名，例如 git、Agent 的名字。 */
  name: string;
  ok: boolean;
  command: string;
  version: string;
  /** 装的版本太旧时，最低要求的版本。 */
  minimum: string;
  /** 本机装了的、用同一个账号的桌面客户端，没有时为空。 */
  app: string;
  /** That desktop app can be opened from Duolo; missing from older hosts. */
  appOpens?: boolean;
  /** `command` isn't installed, but this other one of the same product is (`dsh` without `dsh-tui`): with `ok`, enough for chat, and `version` is its. Missing from older hosts. */
  part?: string;
  /** Its command is there but can't be run (a script whose Node is gone). */
  broken?: boolean;
  /** The file the user said it is, while that one is in use; missing from older hosts. */
  location?: string;
  /** 有没有登录；不知道时为 null。 */
  signedIn: boolean | null;
  /** 能一键安装、太旧时能一键升级、能一键登录。 */
  canInstall: boolean;
  canUpdate: boolean;
  canSignIn: boolean;
  /** 装了的能一键升级（不管旧不旧），有新版本时用。 */
  updatable: boolean;
}

/** 检查更新的结果。 */
/** 和手机之间的连接（`duolo_link::Status`）。`error` 是错误码。 */
export type LinkStatus =
  | { state: "off" }
  | { state: "connecting" }
  | { state: "online" }
  /** Remote control paused from the menu bar / tray: off the server until resumed. */
  | { state: "paused" }
  | { state: "offline"; error: string };

/** Why this computer was offline for phones in the last 30 days (`uptime::OfflineSummary`). */
export interface OfflineSummary {
  sleep: number;
  update: number;
  quit: number;
  /** Gone without quitting. */
  crash: number;
}

/** Starting at login and staying awake (`view::BackgroundSettingsView`). */
export interface BackgroundSettings {
  launchAtLogin: boolean;
  /** Asked once, after the first phone paired, whether to start at login. */
  loginAsked: boolean;
  keepAwake: boolean;
}

/** Sharing usage statistics (`view::UsageSharingView`). */
export interface UsageSharing {
  on: boolean;
  /** Nothing is ever sent from this build or server: there is nothing to choose. */
  available: boolean;
}

/** What quitting does with the agents (`duolo_core::OnQuit`): Duolo stays without a window, ends and leaves those in
 * terminals running, or stops them all. */
export type OnQuit = "background" | "leave" | "stop";

/** What quitting does, and what would stop with it (`view::QuitOptionsView`). */
export interface QuitOptions {
  live: number;
  /** How many of those go on when Duolo quits without stopping them. */
  kept: number;
  /** Agents in terminals can go on without Duolo on this computer. */
  keeps: boolean;
  /** `null`: ask. */
  remembered: OnQuit | null;
  phones: number;
  /** Automations that are on. */
  automations: number;
}

/** 配好对的手机（`duolo_link::PhoneView`）。 */
export interface PhoneView {
  id: string;
  name: string;
  platform: string;
  online: boolean;
  /** Unix 毫秒。 */
  pairedAt: number;
  lastSeen?: number | null;
}

/** 给手机扫的配对二维码（`duolo_link::Pairing`）。 */
export interface Pairing {
  link: string;
  /** 二维码（SVG）。 */
  svg: string;
  /** Unix 毫秒。 */
  expiresAt: number;
}

/** The QR code that installs the phone app (`duolo_link::InstallCode`): `<server>/app`. */
export interface InstallCode {
  url: string;
  /** The QR code (SVG). */
  svg: string;
}

/** Direction of a LAN peer exchange. */
export type LanDirection = "inbound" | "outbound";

/** Kind of a LAN peer exchange. */
export type LanExchangeKind = "chat" | "file" | "ask" | "reply";

/** Delivery state of a LAN exchange or outbox item. */
export type LanDeliveryStatus = "queued" | "sending" | "delivered" | "failed" | "received";

/** Isolated read-only triage status for an inbound LAN exchange. */
export type LanTriageStatus = "none" | "running" | "ready" | "sent" | "dismissed" | "failed";

/** A paired LAN peer (`duolo_host::lan::LanPeerView`). */
export interface LanPeerView {
  peerId: string;
  displayName: string;
  bio: string;
  online: boolean;
  addrs: string[];
  pairedAt: number;
  lastSeen: number | null;
}

/** A peer discovered via UDP multicast hint (`duolo_host::lan::LanDiscoveredPeerView`). */
export interface LanDiscoveredPeerView {
  peerId: string;
  displayName: string;
  bio: string;
  addrs: string[];
  port: number;
  lastSeen: number;
  alreadyPaired: boolean;
}

/** An incoming Track A pair request awaiting SAS verification (`duolo_host::lan::LanPairRequestView`). */
export interface LanPairRequestView {
  requestId: string;
  peerId: string;
  displayName: string;
  bio: string;
  addr: string;
  sasCode: string;
  createdAt: number;
  expiresAt: number;
}

/** Outbound Track A pairing challenge returned when initiating pairing (`duolo_host::lan::LanPairingChallenge`). */
export interface LanPairingChallenge {
  requestId: string;
  peerId: string;
  displayName: string;
  addr: string;
  sasCode: string;
  expiresAt: number;
}

/** Active Track B invite with QR SVG and 6-digit code (`duolo_host::lan::LanInviteView`). */
export interface LanInviteView {
  inviteId: string;
  payload: string;
  addrs: string[];
  code: string;
  qrSvg: string;
  createdAt: number;
  expiresAt: number;
  attemptsLeft: number;
}

/** A structured LAN exchange (`chat`, `file`, `ask`, `reply`) (`duolo_host::lan::LanExchangeView`). */
export interface LanExchangeView {
  exchangeId: string;
  peerId: string;
  peerName: string;
  direction: LanDirection;
  kind: LanExchangeKind;
  text: string;
  projectId: string | null;
  replyToId: string | null;
  createdAt: number;
  deliveryStatus: LanDeliveryStatus;
  deliveryError: string | null;
  fileName: string | null;
  fileSize: number | null;
  filePath: string | null;
  fileSha256: string | null;
  triageStatus: LanTriageStatus;
  draftReply: string | null;
  redactionWarnings: string[];
  triageError: string | null;
}

/** Full LAN peer-to-peer state snapshot (`duolo_host::lan::LanSnapshot`). */
export interface LanSnapshot {
  enabled: boolean;
  online: boolean;
  peerId: string;
  displayName: string;
  bio: string;
  allowedProjects: string[];
  listenPort: number | null;
  candidateIps: string[];
  peers: LanPeerView[];
  discovered: LanDiscoveredPeerView[];
  incomingPairRequests: LanPairRequestView[];
  exchanges: LanExchangeView[];
  activeInvite: LanInviteView | null;
  pendingCount: number;
}

export interface Updates {
  /** Duolo 的新版本，已经是最新时为 null。 */
  duolo: { version: string; url: string; /** 能在应用里直接更新并重启；否则只能打开下载页。 */ installable: boolean } | null;
  /** 没查到 Duolo 有没有新版本（网络不通）。 */
  duoloFailed: boolean;
  /** 各个 Agent 的最新版本，按 Agent 的种类；查不到的不在里面。 */
  agents: Record<string, string>;
}

/** What the background check knows about the agents' releases (also sent as the `agent-updates` event). */
export interface AgentUpdates {
  /** "Check for agent updates in the background" is on: with it off, nothing is hinted. */
  enabled: boolean;
  /** The newest release of each agent, by plugin id. */
  latest: Record<string, string>;
  /** The release of each agent not to hint about, by plugin id. */
  dismissed: Record<string, string>;
  /** The release an update left each agent short of, by plugin id: not offered in the settings either. */
  unreachable: Record<string, string>;
}

/** 能直接安装的 Duolo 新版本（后台查到时发 `app-update` 事件）。 */
export interface AppUpdate {
  version: string;
  /** 更新说明。 */
  notes: string | null;
  /** Downloaded already: Duolo offers the restart when the window is opened. */
  ready: boolean;
}

/** Installing or updating an agent, or signing in to its account; `fix` is another agent on this computer installing it. */
export type SetupStep = "install" | "update" | "login" | "chatLogin" | "fix" | "limitReset";

/** How a setup run ended (the `setup-exit` event). */
export interface SetupExit {
  run: number;
  success: boolean;
  /** Why it failed, when Duolo knows. */
  cause?: "nodeNeeded" | "nodeMissing" | "nodeTooOld" | "toolTooOld" | "permission" | "network";
  /** The Node it needs (`nodeNeeded`), or the other command and its version (`toolTooOld`). */
  detail?: string;
  /** Agents on this computer that could install it instead, the default writer first. */
  helpers?: string[];
}

/** 一种 Agent 的一个账号。 */
export interface AgentAccount {
  /** 账号的文件夹，默认账号是空字符串。 */
  id: string;
  /** 从哪里来：`default`、`duolo`，或者别的软件的名字（例如 Orca）。 */
  source: string;
  /** 登录的邮箱，查不出来时为空。 */
  email: string;
  signedIn: boolean | null;
  chosen: boolean;
  /** The name the user gave it; empty for who is signed in. The three below are missing from an older host. */
  name?: string;
  /** Left out when switching automatically. */
  paused?: boolean;
  /** Its number when nobody is known to be signed in ("Account 2"), whatever its place in the list. */
  number?: number;
  /** The names of the values saved for reading its usage (`UsageKey.name`); the values stay in the credential store. */
  usageKeys?: string[];
}

/** One value the user can save for reading an account's usage. A region is `global` or `china`. */
export interface UsageKey {
  name: string;
  kind: "apiKey" | "cookie" | "group" | "workspace" | "region";
}

/** 任务现在用的账号的额度（左下角），和 `view.rs` 的 `UsageView` 一致。 */
export interface AccountUsage {
  /** Agent 的种类。 */
  agent: string;
  /** 账号的文件夹，默认账号是空字符串。 */
  account: string;
  /** 账号从哪里来，同 `AgentAccount.source`。 */
  source: string;
  /** The name the user gave the account; missing from an older host. */
  name?: string;
  /** 登录的邮箱，不知道时为空。 */
  email: string;
  /** 套餐（`Max 20x`、`Pro`…）。 */
  plan: string | null;
  /** 订阅续到什么时候（Unix 秒）。 */
  renewsAt: number | null;
  /** 按窗口从短到长，按模型的排在后面；还没查到时为空。 */
  windows: UsageWindow[];
  /** 超额用量 / 余额。 */
  extra: ExtraUsage | null;
  /** Codex：还能用几次额度重置。 */
  resetCredits: number | null;
  /** 显示的数据是什么时候查到的（Unix 秒）。 */
  checkedAt: number | null;
  /** Why the latest check failed; `expired` updates the next time the agent runs with this account. */
  problem: "signedOut" | "expired" | "failed" | null;
}

/** `AccountPlugins` in `duolo-host/src/plugins.rs`. */
export interface AccountPlugins {
  meter: boolean;
  tokens: boolean;
}

/** Tokens by kind (`duolo_core::tokens::Tokens`): `input` is what wasn't read from the cache. */
export interface Tokens {
  input: number;
  cacheRead: number;
  cacheWrite: number;
  output: number;
}

/** `duolo_core::tokens::TokenReport`. */
export interface TokenReport {
  at: number;
  days: number;
  /** The buckets are hours, not days. */
  hourly: boolean;
  total: Tokens;
  sessions: number;
  agents: { agent: string; name: string; color?: string; tokens: Tokens; sessions: number }[];
  models: { model: string; agent: string; tokens: Tokens }[];
  /** Oldest first; `start` in Unix seconds, `agents` each agent's total in `agents`' order. */
  buckets: { start: number; agents: number[] }[];
}

export interface ProviderUsage {
  plugin: string;
  id: string;
  title: string;
  windows: { minutes: number; percent: number; resetsAt: number | null }[];
}

export interface UsageWindow {
  /** 窗口多长：300 是 5 小时，10080 是一周。 */
  minutes: number;
  /** 只算某个模型的窗口（`Opus`）；null 是所有模型合起来的。 */
  model: string | null;
  /** 用了多少，0–100。 */
  percent: number;
  /** 什么时候重新计算（Unix 秒）。 */
  resetsAt: number | null;
  /** 颜色：80% 起 `warning`，95% 起 `critical`。 */
  level: "normal" | "warning" | "critical";
  /** 照现在的速度什么时候用完（Unix 秒），早于重新计算时才有。 */
  runsOutAt: number | null;
}

/** Extra usage or prepaid balance reported beyond subscription quota windows. */
export type ExtraUsage =
  | { kind: "spend"; currency: string; spent: number; limit: number | null }
  | { kind: "credits"; balance: number; unlimited: boolean }
  | { kind: "balance"; currency: string; balance: number };

/** 一种 Agent 的名字和图标。 */
/** Settings → Appearance (see docs/plugin-p0.md, "Appearance"). */
export interface PluginVisuals {
  plugin: string;
  fonts: { target: "interface" | "monospace"; file: string }[];
  icons: Record<string, string>;
  styles: { part: string; radius: number | null; font_size: number | null }[];
}

export interface Appearance {
  visuals?: PluginVisuals[];
  themes: ThemeView[];
  /** A theme id, or "auto" to follow the system with themeLight / themeDark. */
  theme: string;
  themeLight: string;
  themeDark: string;
  /** What is wrong with theme plugins, in the current language. */
  problems: PluginProblem[];
  /** Where theme plugins go. */
  pluginsDir: string;
  /** Sounds plugins play for alerts. */
  sounds: PluginSound[];
  /** 0–100. */
  soundVolume: number;
  soundMuted: boolean;
  /** Contrast of borders and secondary text, in percent (50–200). */
  appearanceContrast?: number;
  /** How solid floating surfaces are, in percent (40–100). */
  glassOpacity?: number;
}

export type SoundEvent = "needs_you" | "done" | "failed";

export interface PluginSound {
  event: SoundEvent;
  plugin: string;
  file: string;
}

export interface ThemeView {
  /** `<plugin id>/<theme id>`. */
  id: string;
  label: string;
  plugin: string;
  base: "light" | "dark";
  /** Groups the variants of one look into one card; missing means the plugin groups them. */
  family?: string | null;
  /** CSS variable (without `--`) → value. */
  vars: Record<string, string>;
  wallpaper: Wallpaper | null;
}

/** A theme's wallpaper: a file in the plugin folder, see `pluginFileUrl`. */
export interface Wallpaper {
  plugin: string;
  file: string;
  video: boolean;
  /** Pixels. */
  blur: number;
  /** 0–1. */
  opacity: number;
  /** "sidebar", "terminal". */
  behind: string[];
}

export interface PluginProblem {
  plugin: string;
  error: boolean;
  message: string;
}

/** One plugin on Settings → Plugins (`PluginInfo` in crates/duolo-plugin-host). */
export type DesktopPrompt = { kind: "login" } | { kind: "plugin"; plugin: PluginInfo; node: PluginNode | null };

export interface PluginNode {
  state: "ready" | "missing" | "downloading" | "failed" | "unsupported";
  version: string;
  size: number;
  done: number;
  error: string | null;
}

/** What a capability lets a plugin do (`CapabilityView` in crates/duolo-host/src/view.rs). */
export interface CapabilityInfo {
  name: string;
  /** In the user's language; an unknown name as it is. */
  text: string;
  /** Acts for the user in a way they might not expect. */
  highRisk: boolean;
}

/** Settings → Plugins → Discover (`CatalogView` in crates/duolo-host/src/view.rs). */
export interface CatalogView {
  entries: CatalogEntry[];
  /** Catalogs that could not be fetched (their cached copy is shown). */
  errors: string[];
  /** When the index in use was fetched, Unix seconds; null when never. */
  fetchedAt: number | null;
}

/** A plugin listed in a catalog. */
export interface CatalogEntry {
  id: string;
  name: string;
  description: string;
  version: string;
  author: string;
  tags: string[];
  homepage: string | null;
  /** A name from the shared icon set. */
  icon: string | null;
  execution: string;
  /** What it asks for, as the catalog lists it. */
  capabilityInfo: CapabilityInfo[];
  catalog: string;
  /** The version installed now; null when not installed. */
  installed: string | null;
}

/** What installing put in place. */
export interface InstalledPlugin {
  id: string;
  /** Runs code and waits for the user's agreement. */
  needsConsent: boolean;
}

export interface PluginInfo {
  needsNode: boolean;
  /** What enabling it agrees to now; passed back to `pluginEnable`. Null when the manifest can't be read. */
  fingerprint: string | null;
  id: string;
  name: string;
  version: string;
  description: string | null;
  origin: "builtin" | "user" | "dev";
  /** `data`, `web` or `program`; empty when the manifest could not be read. */
  execution: string;
  ok: boolean;
  enabled: boolean;
  /** Whether the user agreed to what it may do now. */
  consent: "notNeeded" | "given" | "needed" | "changed";
  /** Capability names, e.g. `task:read`, `net:api.example.com`. */
  capabilities: string[];
  /** `capabilities`, in the same order, described in the user's language by the backend. */
  capabilityInfo: CapabilityInfo[];
  granted: string[];
  problems: { error: boolean; message: string }[];
  running: boolean;
  /** Crashes in the last ten minutes. */
  crashes: number;
  dir: string | null;
  commands: { id: string; title: string }[];
}

export interface PluginWidget {
  id: string;
  label: string;
  placement: "float" | "dock:sidebar" | "dock:statusbar";
  blocks: TaskPanel["blocks"];
}

export interface PluginsView {
  widgets: PluginWidget[];
  /** Which plugin draws each view compiled into the app (`ViewInfo` in crates/duolo-plugin-host/src/actions.rs). */
  views: { view: NativeView; plugin: string }[];
  /** Native contributions and the plugin offering each (`NativeInfo` in crates/duolo-plugin-host/src/actions.rs). */
  natives: { point: "task_sources" | "naming_providers"; native: string; plugin: string }[];
  /** What plugins put in the interface outside the task toolbar, by slot (`EntryInfo` in
   *  crates/duolo-plugin-host/src/actions.rs). */
  entries: PluginEntry[];
  plugins: PluginInfo[];
  node: PluginNode | null;
  /** Safe mode: only built-in plugins are loaded. */
  safe: boolean;
  /** Where plugins are installed (`~/.duolo/plugins`). */
  dir: string;
}

/** A window compiled into the app that a built-in plugin draws, by the name its manifest gives the panel
 *  (`native = "…"`); the windows come with the plugins' UI (`plugins/views.tsx`). */
export type NativeView = string;

/** What a plugin puts in one slot of the interface outside the task toolbar (`EntryInfo`): `project.menu` (the
 *  sidebar's project and task menus), `sidebar.footer` and `sidebar.top` (a button at the bottom or the top of the
 *  sidebar), `app.dock` (a button at the top that docks the window at the right of the main window), and slots
 *  added later (`slot` in crates/duolo-plugin-api/src/manifest.rs). It opens one of the plugin's windows. */
export interface PluginEntry {
  /** `<plugin id>:<slot>:<entry id>`: an entry id is unique within its slot only. */
  id: string;
  plugin: string;
  slot: string;
  /** The tooltip or menu text, in the current language. */
  title: string;
  /** A name from the manifest's allowed icons. */
  icon: string | null;
  /** A monochrome SVG from the plugin folder, drawn as a mask. */
  iconSvg: string | null;
  panel: TaskPanel;
}

export interface TaskPanel {
  native?: NativeView;
  id: string;
  title: string;
  blocks: { type: "heading" | "text" | "code"; text: string }[];
}

/** A plugin's toolbar button or "More" menu item (`TaskActionInfo` in crates/duolo-plugin-host/src/actions.rs). */
export interface TaskAction {
  /** `plugin:<plugin id>:<action id>`: the toolbar entry id, kept in `TaskToolbar`. */
  id: string;
  plugin: string;
  pluginName: string;
  /** The action id inside the plugin, as `taskActions/setState` names it. */
  action: string;
  /** The plugin command a click runs. */
  command: string;
  panel?: TaskPanel;
  /** Tooltip of the button, text of the menu item; in the current language. */
  title: string;
  /** A name from the manifest's allowed icons. */
  icon: string | null;
  /** A monochrome SVG from the plugin folder, used as a mask. */
  iconSvg: string | null;
  when: string | null;
  shortcut?: string | null;
  widget?: string;
  group: "agent" | "git" | "view";
  order: number;
  /** An item of the "More" menu rather than a toolbar button. */
  menu: boolean;
}

/** `plugin-action-state` event: a plugin set the badge or busy state of one of its buttons on a task. */
export interface PluginActionState {
  plugin: string;
  task: number;
  action: string;
  badge: string | null;
  busy: boolean;
}

export interface AgentPlugin {
  id: string;
  package?: string | null;
  name: string;
  /** 单色 SVG，没有时显示首字母。 */
  icon: string | null;
  /** Optional multicolor SVG logo used on desktop when available. */
  logo?: string;
  /** 图标的颜色，没有时跟随文字颜色。 */
  color: string | null;
  /** 能不能用来审阅。 */
  reviews: boolean;
  /** 能不能在聊天模式下运行。 */
  chat: boolean;
  /** It reviews with read-only tools; otherwise it is told not to change anything and checked afterwards. */
  reviewsReadOnly: boolean;
  /** It can be used with more than one account. */
  accounts: boolean;
  /** When one of them runs out the next takes over by itself. Not said by a remote host of an older version, where all did. */
  switchesAccounts?: boolean;
  /** One account can't open another's conversations: going on with another starts a new session. Not said by an older host. */
  sessionsApart?: boolean;
  /** Settings → AI accounts has something to show or do about its account. A remote host of an older version says neither. */
  hasAccount?: boolean;
  /** What to type in it to sign in, when it has no command for that (`/login`). */
  loginCommand?: string | null;
  /** Its usage-limit resets are used in the agent itself, opened with this command (`/limit-reset`). */
  resetCommand?: string | null;
  /** The provider's page for using them. */
  resetPage?: string | null;
  /** What can be saved for reading its accounts' usage. Not said by a remote host of an older version. */
  usageKeys?: UsageKey[];
  /** 在终端里能选的权限。 */
  permissions: Permission[];
  /** 聊天模式下能选的权限。 */
  chatPermissions: Permission[];
  /** Added in Settings → Agents, so it can be removed there. */
  custom: boolean;
  /** Runs only in chat mode: an ACP agent without a terminal interface. */
  chatOnly: boolean;
  /** As Duolo Bot it gets the bot's instructions only in the conversation (it takes them in none of its ways). */
  botByMessage: boolean;
  /** A model can be chosen for it in the terminal; in chat mode one always can. */
  models: boolean;
  /** Its tools that run a shell command, as its records name them (`[transcript].command_tools`). */
  commandTools?: string[];
}

/** A model an agent offers (`duolo_core::models::ModelInfo`). */
export interface ModelInfo {
  /** What the agent takes to pick it. */
  id: string;
  /** The agent's name for it; left out when it gives none. */
  name?: string;
  description?: string;
  /** The full id behind an alias, as the agent's records name it; left out when it doesn't say. */
  resolved?: string;
  /** The one it uses when none is chosen; left out when not. */
  default?: boolean;
  /** Valid for a manually entered id, omitted from suggestions. */
  hidden?: boolean;
  efforts?: string[];
  defaultEffort?: string;
}

/** The models an agent offers with an account (`view.rs` `ModelsView`). */
export interface AgentModels {
  /** Account used to look up these models, even when the picker is on Auto. */
  account: string;
  /** As last listed; empty when never. */
  models: ModelInfo[];
  /** The list is good for the terminal too, not only chat mode. */
  terminal: boolean;
  checkedAt: number | null;
  /** It can be listed again without a session (the refresh button). */
  canList: boolean;
  /** Missing or perhaps out of date: ask again with `stale`. */
  stale: boolean;
  modelOverridden?: boolean;
  effortOverridden?: boolean;
}

/** An agent of the user's own, as filled in under Settings → Agents. */
export interface CustomAgent {
  name: string;
  /** The command line that starts it: the program, then arguments. */
  command: string;
  /** How the first message is handed to it. */
  prompt: "argument" | "flag" | "paste";
  /** For `flag`: the option joined to the first message, e.g. `--prompt=`. */
  promptFlag: string;
  /** The arguments that make it ask for nothing; empty when it has none. */
  fullAccess: string;
  /** The command line of its ACP server, for chat mode; alone, the agent runs only in chat mode. */
  acp: string;
}

/** An agent in the ACP Registry, as Settings → Agents lists it. */
export interface AcpListing {
  id: string;
  name: string;
  version: string;
  description: string;
  website: string | null;
  license: string | null;
  icon: string | null;
  /** How it would run here; null when it has nothing for this system. */
  via: "binary" | "npx" | "uvx" | null;
  /** The agent here that stands for it (built in, or added before). */
  added: string | null;
}

/** 关闭任务的结果。 */
export interface Closed {
  /** 没提交的改动保存到了哪个分支。 */
  savedTo: string | null;
  /** 工作目录没法安全删除，留在了这里。 */
  leftAt: string | null;
}

export interface Diff {
  files: number;
  insertions: number;
  deletions: number;
}

/** 任务改了哪些文件（包括没提交的改动和新文件），相对任务分出来的提交。 */
export interface Changes {
  /** 从哪个提交算起。 */
  from: string;
  /** 算到哪里（worktree 现在的样子）。看某个文件的 diff 时原样交回。 */
  to: string;
  files: FileChange[];
  /** 文件太多时没列出来的个数。 */
  more: number;
  uncommitted: boolean;
  /** 分出来之后的提交数。 */
  commits: number;
}

export interface FileChange {
  path: string;
  oldPath: string | null;
  kind: "added" | "modified" | "deleted" | "renamed";
  insertions: number;
  deletions: number;
  binary: boolean;
}

export interface FileDiff {
  hunks: Hunk[];
  binary: boolean;
  /** 文件太大，没有算 diff。 */
  tooLarge: boolean;
  /** diff 太长，后面截掉了。 */
  truncated: boolean;
}

export interface TaskFileEntry {
  path: string;
  dir: boolean;
}

export interface TaskFiles {
  entries: TaskFileEntry[];
  truncated: boolean;
}

/** A file as the side panel shows it. Neither `text` nor `preview`: only another app can open it. */
export interface DocumentView {
  /** Relative to the task's folder when inside it, otherwise absolute; opens the same file again. */
  path: string;
  /** A long file's part around the line asked for. */
  text: { content: string; firstLine: number; shownLines: number; totalLines: number; truncated: boolean } | null;
  preview: "markdown" | "html" | "image" | null;
  /** Where the file is served for its preview, see `previewUrl`. */
  token: string | null;
  file: string | null;
  /** The address of an HTML page with its scripts running; null when it can only be shown without. */
  page: string | null;
  /** Changes when the file does. */
  version: string;
}

/** A whole text file to edit, its lines joined with `\n`. */
export interface EditText {
  content: string;
  /** Names these exact contents: saving with it finds out whether the file was changed since. */
  version: string;
  /** Its encoding and line endings, handed back to make it again when it is gone. */
  format?: string;
}

/** A text file in the user's notes' folder. */
export interface Note {
  path: string;
  /** Its first line; empty when it has none. */
  title: string;
  excerpt: string;
  /** Milliseconds since 1970. */
  modified: number;
}

type FilePlace = Pick<Task, "worktree" | "host">;

export interface Hunk {
  section: string;
  oldStart: number;
  newStart: number;
  lines: DiffLine[];
}

export interface DiffLine {
  kind: "context" | "added" | "deleted";
  old: number | null;
  new: number | null;
  text: string;
}

/** diff 上的一条留言。`old` 为 true 时留在删掉的行上，行号是原来的文件里的。 */
export interface LineComment {
  path: string;
  start: number;
  end: number;
  old: boolean;
  code: string;
  body: string;
}

export interface Merged {
  base: string;
  commit: string;
  fastForward: boolean;
  /** 先提交了没提交的改动。 */
  committed: boolean;
  /** 基准分支检出在哪个文件夹；没检出时为 null。 */
  worktree: string | null;
  /** The remote the branch and the merge were pushed to; null when not pushed. */
  pushed: string | null;
}

/** What merging a task into its base would do now. */
export interface MergeCheck {
  /** The base branch it checked against. */
  base: string;
  /** Commits on the task's branch the base doesn't have. */
  ahead: boolean;
  /** Changes not committed yet; merging commits them first. */
  uncommitted: boolean;
  /** Files that would conflict (committed changes only). */
  conflicts: string[];
  /** The repository has a remote to push the merge to (left out by an older host). */
  hasRemote?: boolean;
}

/** PR 能合并到远程的哪些分支，默认哪个。 */
export interface ReviewBase { branch: string; title: string; number: number; forge: Forge }

export type Forge = "github" | "gitlab";

export interface PrTarget {
  forge?: Forge | null;
  template?: string | null;
  remote: string;
  /** 任务所在的分支。 */
  head: string;
  branches: string[];
  base: string;
  /** The remote's host when only git push is available: the branch is only pushed, with no pull request to describe. */
  pushedOnly?: string | null;
}

export interface PullRequest {
  forge?: Forge | null;
  url: string;
  /** 本来就有开着的 PR，只推送了新提交。 */
  existed: boolean;
  /** The remote's host when only git push is available: only the branch was pushed, `url` is its server's link or empty. */
  pushedOnly?: string | null;
}

/** 一个 git 仓库。在项目里时 `name` 是相对项目文件夹的路径（项目本身就是仓库时为空）。 */
/** A task's repository and its branch's pull request, as the code host has it now. */
export interface RepoPr {
  name: string;
  branch: string;
  pr: {
    forge?: Forge;
    head?: string;
    base?: string;
    mergeable?: "yes" | "blocked" | "conflicts" | "unknown";
    number: number;
    url: string;
    title: string;
    state: "open" | "merged" | "closed";
    draft: boolean;
    checks: "failure" | "pending" | "success" | "neutral";
  } | null;
  /** Asking the code host failed: why. */
  error: string | null;
  /** No remote, or one on a host Duolo only pushes to: no reviews to show. */
  unhosted?: boolean;
}

export type HostedAction =
  | { kind: "details" | "retry" | "cancelAuto" }
  | { kind: "log" | "retryJob"; job: string }
  | { kind: "removeReviewer"; name: string }
  | { kind: "fix"; ci: boolean; threads: string[]; conflicts: boolean }
  | { kind: "reply"; thread: string; body: string }
  | { kind: "resolve"; thread: string }
  | { kind: "comment"; body: string }
  | { kind: "line"; path: string; line: number; body: string }
  | { kind: "edit"; title?: string; body?: string; reviewers: string[] }
  | { kind: "draft"; draft: boolean }
  | { kind: "open"; open: boolean }
  | { kind: "merge"; how: "merge" | "squash" | "rebase"; auto: boolean }
  | { kind: "files" | "people" }
  | { kind: "viewed"; path: string; viewed: boolean }
  | { kind: "watch"; on: boolean; fixCi: boolean };
/** A file of a pull request as its host has it. `viewed` is null where the host keeps no such mark (GitLab). */
export interface RemoteFile {
  file: FileChange;
  diff: FileDiff;
  viewed: boolean | null;
}
/** What checking a repository's code host found (`duolo pr doctor`). */
export interface HostingCheck {
  name: string;
  remote: string;
  host: string;
  forge: "github" | "gitlab" | null;
  cli: string | null;
  account: string | null;
  server: string | null;
  rate: { remaining: number; limit: number; reset: number } | null;
  problem: string | null;
}
export interface StackEntry { number: number; url: string; title: string; branch: string; base: string }
export interface HostedResult {
  reviewers: string[];
  /** Who can be asked to review (the "people" action). */
  people: { login: string; name: string }[];
  /** Open reviews under this one in a stack (nearest last), and those stacked directly on it. */
  below: StackEntry[];
  above: StackEntry[];
  /** After a merge: the reviews moved down onto the merged one's base. */
  retargeted: number[];
  /** Watched in the background (null: not watched); true when failed checks go to the agent. */
  watching: boolean | null;
  /** The "files" action: up to 300; `more` when it changes more. */
  files: { files: RemoteFile[]; more: boolean } | null;
  autoMerge: boolean;
  checks: { name: string; group: string; state: NonNullable<RepoPr["pr"]>["checks"]; url: string; job: string; run: string }[];
  threads: {
    id: string; path?: string; line?: number; resolved: boolean; resolvable: boolean; outdated: boolean;
    notes: { author: string; body: string }[];
  }[];
  body: string | null;
  log: string | null;
  merged: boolean | null;
  errors: string[];
}

export interface Repo {
  name: string;
  path: string;
  /** Added to the project from elsewhere: it can be taken off again. */
  extra?: boolean;
  /** The branch new tasks start from in it (project settings); unset: the one checked out in it. */
  base?: string;
}

/** One of the signed-in user's repositories, offered to clone. */
export interface AccountRepo {
  forge?: Forge;
  host?: string;
  /** `owner/name`. */
  name: string;
  url: string;
  description: string;
  private: boolean;
}

/** One of several files a single tool call changed. */
export interface ChangedFile {
  path: string;
  insertions?: number;
  deletions?: number;
}

/** Something that happened in a task (as in crates/duolo-core/src/event.rs); the phones use the same format. */
export type TaskEvent = { task: number; seq: number; at: number } & (
  | { type: "task_created" | "task_renamed"; title: string; branch: string }
  | { type: "task_closed" }
  | { type: "conversation_started" }
  | { type: "message"; speaker: "user" | "agent"; agent: number; text: string; transform?: { sent: string; plugins: string[] }; images?: Image[] }
  | { type: "tool"; agent: number; tool: string; target: string; call?: { id: string; failed?: boolean; insertions?: number; deletions?: number; files?: ChangedFile[] } }
  | { type: "thought"; agent: number; text: string }
  | { type: "compacted"; agent: number }
  /** The chat went back to before the event `to`: what was said from there on is undone. `saved`: a commit of the files before. */
  | { type: "rewound"; agent: number; to: number; saved?: string }
  | { type: "status"; agent: number; status: Status }
  | { type: "prompt"; agent: number; question: string; detail: string; options: string[]; questions?: Question[] }
  | { type: "approval"; agent: number; tool: string; target: string }
  | { type: "writer_changed"; from: number; to: number; kind: string }
  | { type: "reviewer_changed"; reviewer: string }
  | { type: "review_started"; reviewer: string }
  | { type: "review_finished"; ok: boolean; verdict: Review["verdict"]; issues: number; summary: string }
  | { type: "diff"; files: number; insertions: number; deletions: number }
  | { type: "notice"; agent: number; text: string }
  | { type: "agent_error"; agent: number; text: string }
);

/** 远程命令（和 crates/duolo-core/src/event.rs 的 Command 一致）。 */
export type RemoteCommand =
  | ({ type: "create_task"; project: string; prompt: string } & NewTaskOptions)
  | { type: "send_message"; task: number; text: string; images?: Image[] }
  | { type: "answer"; task: number; option: number; prompt?: number }
  | { type: "answer_form"; task: number; prompt: number; answers: FormAnswer[] }
  | { type: "interrupt" | "start_review" | "close_task"; task: number }
  | { type: "switch_writer" | "set_reviewer"; task: number; agent: string };

export interface CommandResult {
  ok: boolean;
  task?: number;
  /** 错误码，对应语言包里的 error.*。 */
  error?: string;
}

/** 新建任务的选项，没给的按默认。 */
/** An image sent with a message, kept as `attachments/<id>.<ext>` (crates/duolo-core/src/event.rs `Image`). */
export interface Image {
  id: string;
  mime: string;
  width: number;
  height: number;
  bytes?: number;
  sha256?: string;
}

/** A branch a task can start from, as `commands.rs` `BranchView` says it: `remote` for `origin/topic` with no local
 *  `topic` (a local branch tracking it is made when the task starts). */
export interface BaseBranch {
  name: string;
  remote: boolean;
}

/** What a new task working right on a branch would work on, as `commands.rs` `DirectBranchView` says it. */
export interface DirectBranch {
  /** The local branch; null when what was picked can't be worked on directly. */
  name: string | null;
  /** Checked out in the repository's own folder: the task runs there. */
  here: boolean;
  /** The other folder that has it checked out: a task can't work on it meanwhile. */
  folder: string | null;
}

/** One of a multi-repo task's repositories. */
export interface Checkout {
  name: string;
  branch: string;
  base: string;
}

export interface NewTaskOptions {
  /** 项目里的哪个仓库（路径）。 */
  repo?: string | null;
  /** 基于哪个分支。 */
  base?: string | null;
  /** 新分支名。 */
  branch?: string | null;
  writer?: string;
  reviewer?: string;
  /** 在终端里还是聊天模式下运行，默认和上次一样。 */
  surface?: Surface;
  /** 从哪个 GitHub issue 建的。 */
  issue?: IssueRef | null;
  /** 这个任务的权限，不传时按设置。 */
  permission?: Permission | null;
  /** Images that go with the request (`api.saveImage`). */
  images?: Image[];
  /** The account the writer uses, only that one (`AgentAccount.id`); none: the one chosen for the agent. */
  account?: string | null;
  /** The model the writer runs on, as the agent takes it; none: the agent's own default. */
  model?: string | null;
  /** A quick task's folder: one of the user's, used as it is; none: a new folder of its own. */
  dir?: string | null;
  /** The other repositories of the project the task changes too, besides `repo`. */
  repos?: string[];
  /** The base branch of each of `repos` where chosen (by path). */
  bases?: Record<string, string>;
  /** Work right on `base` (the repository's current branch without one) instead of a new branch made from it. */
  onBase?: boolean;
}

export interface VoiceStatus {
  text: string;
  /** 0~1；还没收到声音时为 null。 */
  level: number | null;
}

export interface VoiceSettings {
  /** Voice input is on at all; leave it out to keep it as it is. */
  enabled?: boolean;
  organize: boolean;
  /** 要认准的词，识别时当热词。 */
  words: string[];
  /** The voice shortcut's preset (see `VOICE_SHORTCUTS`). */
  shortcut?: string;
}

export interface VoiceKeyStatus {
  /** The voice shortcut is registered. */
  active: boolean;
  /** Another program holds it. */
  taken: boolean;
  /** The preset in use (see `VOICE_SHORTCUTS`). */
  shortcut: string;
}

export type SettingsPane = "disk" | "files" | "microphone" | "accessibility" | "speech" | "sound" | "notifications";

/** 系统通知的开关（设置 → 通用），和 `commands.rs` 的 `NotificationSettings` 一致。 */
export interface NotificationPrefs {
  /** 等你确认、回答问题，或者出错了。 */
  needsYou: boolean;
  /** 写完了、审完了。 */
  done: boolean;
}

export interface NotificationSettings extends NotificationPrefs {
  /** 系统的通知权限；`unknown` 是这个系统上查不到。 */
  permission: "granted" | "denied" | "notDetermined" | "unknown";
  microphone: NotificationSettings["permission"];
  /** Whether Duolo, and the agents it runs, may control other apps (macOS Accessibility). */
  accessibility: NotificationSettings["permission"];
}

export interface VoiceResult {
  raw: string;
  organized: string | null;
}

/** 一个 Agent 的唯一标识。 */
export interface AgentRef {
  task: number;
  agent: number;
}

export const agentKey = (r: AgentRef) => `${r.task}:${r.agent}`;

/** An older (remote) host doesn't have the command asked for: it answers "unknown method …". */
export function isUnknownMethod(err: unknown): boolean {
  const message = err && typeof err === "object" ? (err as { message?: unknown }).message : undefined;
  return typeof message === "string" && message.startsWith("unknown method");
}

/** A place in one of Duolo's own scripts, as built. */
export interface UiFrame {
  name?: string;
  file: string;
  line: number;
  column: number;
}

/** An exception in the UI, without its text (`duolo_core::errors::UiError`). */
export interface UiError {
  source: "uncaught" | "unhandled" | "window" | "pane" | "plugin";
  name: string;
  frames: UiFrame[];
  components: UiFrame[];
}

/** Whether errors are reported, and if not, why (`duolo_core::reports::State`). */
export type ErrorReportsState = "on" | "off" | "environment" | "other_server" | "development";

/** An error report as it was sent (`duolo_core::reports::Sent`). */
export interface SentErrorReport {
  at: string;
  report: unknown;
}

/** Logs sent that the server still has. */
export interface DiagnosticsSent {
  id: string;
  /** Unix seconds. */
  at: number;
}

/** Where new tasks and projects go (`StorageView`). */
export interface StorageLocation {
  dir: string;
  isDefault: boolean;
}

export const api = {
  errorReports: () => invoke<ErrorReportsState>("error_reports"),
  setErrorReports: (on: boolean) => invoke<void>("set_error_reports", { on }),
  sentErrorReports: () => invoke<SentErrorReport[]>("sent_error_reports"),
  /** Duolo's logs with private things taken out, to look through before sending. */
  diagnostics: () => invoke<{ text: string; canSend: boolean }>("diagnostics"),
  /** Sends the logs as the user left them; the number to quote. */
  sendDiagnostics: (text: string) => invoke<string>("send_diagnostics", { text }),
  sentDiagnostics: () => invoke<DiagnosticsSent[]>("sent_diagnostics"),
  deleteDiagnostics: (id: string) => invoke<void>("delete_diagnostics", { id }),
  log: (message: string) => void invokeLocal("log", { message }).catch(() => {}),
  /** Records an exception in the UI, without its text (errorReport.ts). */
  uiError: (error: UiError) => void invokeLocal("ui_error", { error }).catch(() => {}),
  snapshot: () => invokeLocal<Snapshot>("snapshot").then(merge),
  /** The page went on or off screen: the backend looks for changes less often while it is off and no phone is connected. */
  pageVisible: (visible: boolean) => void invokeLocal("page_visible", { visible }).catch(() => {}),
  quitSeen: () => invoke<void>("quit_seen"),
  startupNotices: () => invoke<unknown[]>("startup_notices"),
  environment: () => invoke<Check[]>("environment"),
  takeOpenRequest: () => invoke<string | null>("take_open_request"),
  addProject: (path: string) => invoke<string>("add_project", { path }),
  /** The project of quick tasks, made on first use; its id. */
  /** Keeps a quick task as a project of its own, its folder where it is; the project's id. */
  keepAsProject: (task: number, name: string | null) => invoke<string>("keep_as_project", { task, name }),
  scratchProject: () => invoke<string>("scratch_project"),
  /** 把项目挪到 `before` 前面，`before` 为 null 时挪到最后。 */
  /** Projects move among those of their own host. */
  moveProject: (project: string, before: string | null) =>
    invoke<void>("move_project", { project, before: before && !sameHost(project, before) ? null : before }),
  projectsByRecent: () => invoke<boolean>("projects_by_recent"),
  setProjectsByRecent: (on: boolean) => invoke<void>("set_projects_by_recent", { on }),
  dispatchEnabled: () => invoke<boolean>("dispatch_enabled"),
  setDispatchEnabled: (on: boolean) => invoke<void>("set_dispatch_enabled", { on }),
  /** The task toolbar as the user arranged it (`Settings.task_toolbar`). */
  taskToolbar: () => invoke<TaskToolbar>("task_toolbar"),
  setTaskToolbar: (toolbar: TaskToolbar) => invoke<void>("set_task_toolbar", { toolbar }),
  /** Agents on this computer (or `host`) that can list and resume their sessions: id and name. */
  historyAgents: (host?: string) =>
    host ? hostCall<[string, string][]>(host, "history_agents") : invoke<[string, string][]>("history_agents"),
  /**
   * Agent `kind`'s sessions to resume, newest first: in `project` (on its host), or in every folder of this computer
   * (or `host`) when null; the newest ones unless `all`.
   */
  sessionHistory: (project: string | null, kind: string, all: boolean, host?: string) =>
    project === null && host
      ? hostCall<SessionHistory>(host, "session_history", { project: null, kind, all }).then((h) => historyOn(host, h))
      : invoke<SessionHistory>("session_history", { project, kind, all }),
  /**
   * Resumes a session in place in `folder`, in a new task of `project` (the one the folder is in, or one added for
   * it when null); a session a task already resumes opens that task.
   */
  importSession: (project: string | null, folder: string, kind: string, session: string, host?: string) =>
    project === null && host
      ? hostCall<number>(host, "import_session", { project: null, folder, kind, session }).then((id) => remoteTask(host, id))
      : invoke<number>("import_session", { project, folder, kind, session }),
  /** Whether Orca was used on this computer. */
  orcaFound: () => invoke<boolean>("orca_found"),
  orcaScan: () => invoke<OrcaScan>("orca_scan"),
  /**
   * Moves over projects, as they were shown, and sessions with the folder (`root`) of the project each was listed in; what fails is
   * in the answer, the rest goes on.
   */
  orcaImport: (
    projects: { path: string; root: string; setup: string | null }[],
    sessions: { project: string; folder: string; kind: string; session: string }[],
  ) =>
    invoke<OrcaImported>("orca_import", { projects, sessions }),
  /** A session's latest turns. */
  sessionPreview: (folder: string, kind: string, session: string, host?: string) =>
    host
      ? hostCall<SessionTurn[]>(host, "session_preview", { folder, kind, session })
      : invoke<SessionTurn[]>("session_preview", { folder, kind, session }),
  /** A command line that resumes a session in its folder, for a terminal of the user's own. */
  resumeCommand: (folder: string, kind: string, session: string, host?: string) =>
    host
      ? hostCall<string>(host, "resume_command", { folder, kind, session })
      : invoke<string>("resume_command", { folder, kind, session }),
  createTask: (project: string, prompt: string, opts: NewTaskOptions) =>
    invoke<number>("create_task", {
      project,
      prompt,
      repo: opts.repo ?? null,
      base: opts.base ?? null,
      branch: opts.branch ?? null,
      writer: opts.writer || null,
      reviewer: opts.reviewer || null,
      surface: opts.surface ?? null,
      issue: opts.issue ?? null,
      permission: opts.permission ?? null,
      images: opts.images?.length ? opts.images : null,
      account: opts.account ?? null,
      model: opts.model ?? null,
      dir: opts.dir ?? null,
      repos: opts.repos?.length ? opts.repos : null,
      bases: opts.bases && Object.keys(opts.bases).length ? opts.bases : null,
      onBase: opts.onBase || null,
    }),
  taskEvents: (task: number, after: number) => invoke<TaskEvent[]>("task_events", { task, after }),
  execute: (command: RemoteCommand) => invoke<CommandResult>("execute", { command }),
  /** Keeps an image for a message on this computer; the body goes as raw bytes. */
  saveImage: (data: Uint8Array) => invokeLocal<Image>("save_image", data),
  exportCsv: (data: string) => invokeLocal<void>("export_csv", { data }),
  saveImageFile: (path: string) => invokeLocal<Image>("save_image_file", { path }),
  /** Deletes an image taken out of a message before it was sent; never one a task has. */
  discardImage: (id: string) => void invokeLocal<void>("discard_image", { id }).catch(() => {}),
  suggestBranch: (prompt: string) => invoke<string | null>("suggest_branch", { prompt }),
  renameBranch: (task: number, branch: string) => invoke<void>("rename_branch", { task, branch }),
  setBase: (task: number, base: string) => invoke<void>("set_base", { task, base }),
  taskBranches: (task: number) => invoke<string[]>("task_branches", { task }),
  projectRepos: (project: string) => invoke<Repo[]>("project_repos", { project }),
  addRepo: (project: string, name: string | null) => invoke<string>("add_repo", { project, name }),
  /** 设置新任务的初始化命令，null 就是不运行。 */
  setProjectSetup: (project: string, command: string | null) => invoke<void>("set_project_setup", { project, command }),
  setupPreview: (project: string) => invoke<SetupPreview>("setup_preview", { project }),
  projectsHome: () => invoke<string>("projects_home"),
  createProjectFolder: (name: string, parent: string | null) =>
    invoke<string>("create_project_folder", { name, parent }),
  /** The agents on `host`, or on this computer without one. So are the agent commands below. */
  agentPlugins: (host?: string) => onHost<AgentPlugin[]>(host, "agent_plugins"),
  /** A remote host's agents, checked there (this computer's come with `environment`). */
  agentChecks: (host: string) => hostCall<Check[]>(host, "agent_checks"),
  addAgent: (agent: CustomAgent, host?: string) => onHost<string>(host, "add_agent", { agent }),
  removeAgent: (agent: string, host?: string) => onHost<void>(host, "remove_agent", { agent }),
  /** Uses the program at `path` for an agent of this computer, once it has run and said its version; null forgets it. */
  setAgentLocation: (agent: string, path: string | null) => invoke<void>("set_agent_location", { agent, path }),
  /** The ACP Registry's agents; reads the network. */
  acpRegistry: (host?: string) => onHost<AcpListing[]>(host, "acp_registry"),
  /** Adds an ACP Registry agent (downloading its build); returns its id. */
  addAcpAgent: (id: string, host?: string) => onHost<string>(host, "add_acp_agent", { id }),
  appearance: () => invoke<Appearance>("appearance"),
  setAppearance: (theme: string, themeLight: string, themeDark: string) =>
    invoke<void>("set_appearance", { theme, themeLight, themeDark }),
  /** Settings → Plugins: every plugin and what it may do. */
  plugins: () => invoke<PluginsView>("plugins"),
  /** Turns a plugin on; for one that runs code, call only after the consent dialog. */
  pluginInstallNode: () => invoke<void>("plugin_install_node"),
  /** Catalog plugins matching `query`; `refresh` downloads the index again. */
  pluginCatalog: (query: string, refresh = false) => invoke<CatalogView>("plugin_catalog", { query, refresh }),
  /** Installs a catalog plugin by `id`, or one from a folder or git URL (`source`, `url#rev`). */
  pluginAdd: (target: { id: string } | { source: string }) =>
    invoke<InstalledPlugin>("plugin_add", { id: "id" in target ? target.id : null, source: "source" in target ? target.source : null }),
  pluginRemove: (id: string) => invoke<void>("plugin_remove", { id }),
  /** `fingerprint` is the plugin's as the user was shown it; if it changed since, this fails with `pluginChanged`. */
  pluginEnable: (id: string, fingerprint: string | null) => invoke<void>("plugin_enable", { id, fingerprint }),
  pluginDisable: (id: string) => invoke<void>("plugin_disable", { id }),
  pluginLog: (id: string) => invoke<string[]>("plugin_log", { id }),
  /** Runs one of a plugin's commands, on `task` when given. */
  /** A call from a plugin's own panel, on its behalf: the plugin's capabilities apply (`Host::ui_call`). */
  pluginCall: (plugin: string, method: string, params: unknown) =>
    invoke<unknown>("plugin_call", { plugin, method, params }),
  /** Plugins run on this computer, a remote task's included (they reach its host themselves). */
  pluginRun: (plugin: string, command: string, task: number | null, agent: number | null = null) =>
    invokeLocal<unknown>("plugin_run", { plugin, command, task, agent }),
  /** Toolbar buttons and "More" menu items of the plugins that are on; read again on `plugins-changed`. */
  taskActions: () => invoke<TaskAction[]>("task_actions"),
  setSound: (volume: number, muted: boolean) => invoke<void>("set_sound", { volume, muted }),
  /** Settings → Appearance → Interface: contrast (50–200) and glass opacity (40–100), both in percent. */
  setInterface: (contrast: number, glass: number) => invoke<void>("set_interface", { contrast, glass }),
  agentDefaults: () => invoke<{ writer: string; reviewer: string; surface: Surface }>("agent_defaults"),
  renameTask: (task: number, title: string) => invoke<void>("rename_task", { task, title }),
  /** The branches a task can start from: local ones (the current one first), then remote ones with no local twin.
   *  `project` is the repository's project: a remote host's repository is read on that host. */
  branches: (repo: string, project: string) => invoke<BaseBranch[]>("branches", { repo, project }),
  directBranch: (repo: string, project: string, base: string | null) =>
    invoke<DirectBranch>("direct_branch", { repo, project, base }),
  /** `branches` after fetching the remotes (seconds; the earlier fetch's when it fails). */
  reviewBases: (repo: string, project: string) => invoke<ReviewBase[]>("review_bases", { repo, project }),
  fetchBranches: (repo: string, project: string) => invoke<BaseBranch[]>("fetch_branches", { repo, project }),
  /** The issue task source uses the repository's origin. */
  /** 读一个 issue（编号、#123 或链接），拼好需求。 */
  githubIssue: (repo: string, issue: string) => invoke<IssueDraft>("github_issue", { repo, issue }),
  discoverRepos: () => invoke<Repo[]>("discover_repos"),
  /** The git repositories in a folder about to be added as a project (the folder itself when it is one). */
  folderRepos: (path: string) => invoke<Repo[]>("folder_repos", { path }),
  /** The signed-in user's repositories, grouped by code host. */
  githubRepos: () => invoke<AccountRepo[]>("github_repos"),
  /** The branch new tasks start from in one of the project's repositories; null: the one checked out in it. */
  setRepoBase: (project: string, repo: string, base: string | null) =>
    invoke<void>("set_repo_base", { project, repo, base }),
  /** 克隆仓库并加为项目，进度交给 `onProgress`；`cancelClone` 取消（报错码 `cancelled`）。 */
  cloneProject: (url: string, onProgress: (p: CloneProgress) => void) => {
    const channel = new Channel<CloneProgress>();
    channel.onmessage = onProgress;
    return invoke<string>("clone_project", { url, onProgress: channel });
  },
  cancelClone: () => invoke<void>("cancel_clone"),
  /** Clones a repository into a project (into its folder, or next to it when it is itself a repository). */
  cloneRepo: (project: string, url: string, onProgress: (p: CloneProgress) => void) => {
    const channel = new Channel<CloneProgress>();
    channel.onmessage = onProgress;
    return invoke<string>("clone_repo", { project, url, onProgress: channel });
  },
  /** Clones one of several repositories into the folder `group` under ~/DuoloProjects, adding no project yet. */
  cloneIntoGroup: (url: string, group: string, onProgress: (p: CloneProgress) => void) => {
    const channel = new Channel<CloneProgress>();
    channel.onmessage = onProgress;
    return invoke<string>("clone_into_group", { url, group, onProgress: channel });
  },
  /** Adds a repository from elsewhere to the project; its root. */
  addExistingRepo: (project: string, path: string) => invoke<string>("add_existing_repo", { project, path }),
  /** Takes a repository added from elsewhere off the project (its folder stays). */
  removeProjectRepo: (project: string, path: string) => invoke<void>("remove_project_repo", { project, path }),
  nameTask: (task: number, prompt: string) => invoke<void>("name_task", { task, prompt, branch: null }),
  closeTask: (task: number) => invoke<Closed>("close_task", { task }),
  /** 移除项目：先关闭它的任务（改动存到各自的分支），再从列表里去掉；磁盘上的文件夹不动。 */
  removeProject: (project: string) => invoke<Closed[]>("remove_project", { project }),
  /** 新建（id 为 null）或修改定时任务，返回它的编号。 */
  saveAutomation: (id: number | null, input: AutomationInput) => invoke<number>("save_automation", { id, input }),
  removeAutomation: (id: number) => invoke<void>("remove_automation", { id }),
  setAutomationEnabled: (id: number, enabled: boolean) => invoke<void>("set_automation_enabled", { id, enabled }),
  /** 立即运行一次，返回新建的任务。 */
  runAutomation: (id: number) => invoke<number[]>("run_automation", { id }),
  /** 时间表下一次的时间（Unix 秒）；不合法时报错。 */
  previewSchedule: (cron: string) => invoke<number | null>("preview_schedule", { cron }),
  startAgent: (r: AgentRef) => invoke<void>("start_agent", { ...r }),
  /** 换写代码的 Agent，返回接手的 Agent 的编号。 */
  switchWriter: (task: number, kind: string, request?: string) =>
    invoke<number>("switch_writer", { task, kind, request }),
  /** 换账号时开了新会话后，改为接回原来的会话；返回接回的 Agent 的编号。 */
  resumeEarlierSession: (task: number) => invoke<number>("resume_earlier_session", { task }),
  /** The task's agent waiting for usage, or that failed to start after switching accounts, goes on now. */
  restartAgent: (task: number) => invoke<void>("restart_agent", { task }),
  /** Signs the task's chat-mode writer in with a method the agent carries out itself, then starts it again. */
  chatSignIn: (task: number, method: string) => invoke<void>("chat_sign_in", { task, method }),
  /** The task's chat-mode writer could not pick its earlier session up: starts a new one told the conversation so far. */
  chatNewSession: (task: number) => invoke<void>("chat_new_session", { task }),
  /** The account the task's writer uses (null: the one chosen for the agent), from its next start, or now (`restart`). */
  setTaskAccount: (task: number, account: string | null, restart: boolean) =>
    invoke<void>("set_task_account", { task, account, restart }),
  /**
   * The task's running writer goes on with `account`, just chosen for its kind; an error when either is another one by now.
   * `dropDraft`: the user knows that what is typed in its terminal and not sent is lost. Without it, such text is an error.
   */
  followChosenAccount: (writer: AgentRef, account: string, dropDraft: boolean) =>
    invoke<void>("follow_chosen_account", { ...writer, account, dropDraft }),
  /** 在任务里开一个终端（用户自己的 shell，在任务的工作目录里）。返回它的编号。 */
  openShell: (task: number) => invoke<number>("open_shell", { task }),
  /** A shell in the task with the agent's start command typed, not run; returns the shell. */
  openLaunchShell: (task: number, agent: number) => invoke<number>("open_launch_shell", { task, agent }),
  closeShell: (task: number, agent: number) => invoke<void>("close_shell", { task, agent }),
  /** 分出新任务：照着现在的代码新建工作区，`kind` 带着交接说明接着做，原来的任务不停。返回新任务。 */
  forkTask: (task: number, kind: string, request: string) => invoke<number>("fork_task", { task, kind, request }),
  /** 换个方式运行写代码的 Agent，接着同一个会话。 */
  setSurface: (task: number, surface: Surface) => invoke<void>("set_surface", { task, surface }),
  /** `restart`：在终端里运行的马上接着同一次会话重新启动（否则下次启动生效）。 */
  setTaskPermission: (task: number, permission: Permission | null, restart = false) =>
    invoke<void>("set_task_permission", { task, permission, restart }),
  setTaskModel: (task: number, agent: number, model: string | null, effort: string | null, restart: boolean) =>
    invoke<void>("set_task_model", { task, agent, model, effort, restart }),
  /** Opens the terminal agent's own menu of models, or of reasoning levels. */
  openModelMenu: (task: number, agent: number, effort: boolean) =>
    invoke<void>("open_model_menu", { task, agent, effort }),
  launchSettings: () => invoke<LaunchSettings>("launch_settings"),
  setLaunchSettings: (settings: LaunchSettings) => invoke<void>("set_launch_settings", { settings }),
  setReviewer: (task: number, kind: string) => invoke<void>("set_reviewer", { task, kind }),
  /** Run the writer’s native first pass without changing the preferred reviewer. */
  startSelfReview: (task: number, agent: number) => invoke<void>("start_self_review", { task, agent }),
  startReview: (task: number, reviewer?: string) => invoke<void>("start_review", { task, reviewer }),
  cancelReview: (task: number) => invoke<void>("cancel_review", { task }),
  /** Sends the writer review round `round`'s open findings (or only `items`), worded by the computer as for phones. */
  /** Open P0 findings, or `items`; `fixer` (another agent) takes the task over to fix them. */
  sendFindings: (task: number, round: number, items?: number[], fixer?: string) =>
    invoke<void>("send_findings", { task, round, items: items ?? null, fixer: fixer ?? null }),
  /** 打开调度：返回 bot 的任务，第一次打开时新建。 */
  openBot: () => invoke<number>("open_bot"),
  newBotConversation: () => invoke<void>("new_bot_conversation"),
  /** 批准 bot 的方案：建任务、启动 Agent，返回建好的任务。 */
  /** `items`: ticked items (from 1: tasks, automations, actions); omitted means all. */
  approvePlan: (plan: number, items?: number[]) => invoke<number[]>("approve_plan", { plan, items: items ?? null }),
  botHome: () => invoke<BotHome>("bot_home"),
  /** Patrol right now; returns how many findings were sent to the bot. */
  runPatrol: () => invoke<number>("run_patrol"),
  cancelWake: (id: number) => invoke<void>("cancel_wake", { id }),
  setPatrolEnabled: (id: string, on: boolean) => invoke<void>("set_patrol_enabled", { id, on }),
  /** The answer to "turn on patrols?" on the home; not asked again. */
  answerPatrols: (on: boolean) => invoke<void>("answer_patrols", { on }),
  /** Whether each risk level needs your approval. */
  botAutonomy: () => invoke<Autonomy>("bot_autonomy"),
  setBotAutonomy: (level: Autonomy) => invoke<void>("set_bot_autonomy", { level }),
  botAgent: () => invoke<string>("bot_agent"),
  setBotAgent: (kind: string) => invoke<void>("set_bot_agent", { kind }),
  discardPlan: (plan: number) => invoke<void>("discard_plan", { plan }),
  /** 对审阅里一条"不改"的决定：同意不改，或者还是要改。 */
  decideFinding: (task: number, item: number, decision: "accepted" | "must_fix") =>
    invoke<void>("decide_finding", { task, item, decision }),
  write: (r: AgentRef, data: string, scroll?: boolean) =>
    invoke<void>("write", scroll ? { ...r, data, scroll } : { ...r, data }),
  newline: (r: AgentRef) => invoke<void>("newline", { ...r }),
  flushQueued: (r: AgentRef) => invoke<void>("flush_queued", { ...r }),
  clearQueued: (r: AgentRef) => invoke<void>("clear_queued", { ...r }),
  /** Takes a waiting chat message back; false when the agent had read it. */
  withdrawWaiting: (r: AgentRef, message: number) => invoke<boolean>("withdraw_waiting", { ...r, message }),
  /** Stops what the agent does so that it reads this waiting chat message now. */
  sendWaitingNow: (r: AgentRef, message: number) => invoke<void>("send_waiting_now", { ...r, message }),
  /** Moves a waiting chat message before another, or behind all; false when it was read meanwhile. */
  moveWaiting: (r: AgentRef, message: number, before: number | null) => invoke<boolean>("move_waiting", { ...r, message, before }),
  /** Whether the agent still downloads what it needs on its first start (its terminal may stay empty meanwhile). */
  firstStartPending: (r: AgentRef) => invoke<boolean>("first_start_pending", { ...r }),
  /** The latest turns of a terminal agent whose conversation isn't in `taskEvents`; null for the others. */
  unrecordedTurns: (r: AgentRef) => invoke<SessionTurn[] | null>("unrecorded_turns", { ...r }),
  chatCommands: (r: AgentRef) => invoke<ChatCommand[]>("chat_commands", { ...r }),
  toolDetail: (r: AgentRef, call: string) => invoke<ToolDetail | null>("tool_detail", { ...r, call }),
  stopBackground: (r: AgentRef, id: string) => invoke<boolean>("stop_background", { ...r, id }),
  rewindPoints: (r: AgentRef) => invoke<RewindPoint[]>("rewind_points", { ...r }),
  rewindChat: (r: AgentRef, seq: number, files: boolean) => invoke<unknown>("rewind_chat", { ...r, seq, files }),
  sendChatContext: (r: AgentRef, text: string, refs: import("../ui/context").Reference[], images: Image[]) =>
    invokeLocal<void>("send_chat_context", { ...r, text, refs, images }),
  insertContext: (r: AgentRef, session: number, refs: import("../ui/context").Reference[]) =>
    invoke<void>("insert_context", { ...r, session, refs }),
  sendText: (r: AgentRef, text: string, submit: boolean) => invoke<void>("send_text", { ...r, text, submit }),
  /** Dictated words sent as if typed: into the input box, then Enter. False: a dialog is on screen, left unsent. */
  sendDictated: (r: AgentRef, text: string) => invoke<boolean>("send_dictated", { ...r, text }),
  resize: (r: AgentRef, rows: number, cols: number) => invoke<void>("resize", { ...r, rows, cols }),
  diffStat: (task: number) => invoke<Diff | null>("diff_stat", { task }),
  taskChanges: (task: number) => invoke<Changes>("task_changes", { task }),
  fileDiff: (task: number, from: string, to: string, path: string, oldPath: string | null) =>
    invoke<FileDiff>("file_diff", { task, from, to, path, oldPath }),
  taskFiles: (task: number) => invoke<TaskFiles>("task_files", { task }),
  /** 把 diff 上的留言组成一条消息发给写代码的 Agent。 */
  sendComments: (task: number, comments: LineComment[]) => invoke<void>("send_comments", { task, comments }),
  /** 提交没提交的改动，合并进基准分支。不能快进时 `mergeCommit` 为 true 才建合并提交。 */
  /** `base` is the branch the user confirmed merging into; the merge is refused if the task's base changed since. */
  /** `into`: another local branch to merge into, this once; `push`: then push the task's branch and the merge. */
  mergeTask: (task: number, message: string, mergeCommit: boolean, base: string, into?: string, push = false) =>
    invoke<Merged>("merge_task", { task, message, mergeCommit, base, into: into ?? null, push }),
  /** Pushes a merge whose push failed (the task's branch, then `into`, the base by default); returns the remote. */
  pushMerge: (task: number, into?: string) => invoke<string>("push_merge", { task, into: into ?? null }),
  /** What merging into the base would do now: local git only, a moment. */
  mergeCheck: (task: number) => invoke<MergeCheck>("merge_check", { task }),
  /** Remote branches, code host and proposed review template. */
  prTarget: (task: number) => invoke<PrTarget>("pr_target", { task }),
  /** One action on a specific revision of a pull request or merge request. */
  hostedReview: (task: number, repo: string, pr: NonNullable<RepoPr["pr"]>, action: HostedAction) =>
    invoke<HostedResult>("hosted_review", { task, target: { repo, number: pr.number, url: pr.url, head: pr.head, base: pr.base }, action }),
  hostingCheck: (task: number) => invoke<HostingCheck[]>("hosting_check", { task }),
  taskPullRequests: (task: number) => invoke<RepoPr[]>("task_pull_requests", { task }),
  createPr: (task: number, message: string, title: string, body: string, base: string, draft = false) =>
    invoke<PullRequest>("create_pr", { task, message, title, body, base, draft }),
  /** Shows a folder or file in Finder / File Explorer; on a WSL `host`, through `\\wsl.localhost`. */
  reveal: (path: string, host?: string) =>
    host ? invokeLocal<void>("host_reveal", { host, path }) : invokeLocal<void>("reveal", { path }),
  openDocument: (path: string, { worktree, host }: Pick<Task, "worktree" | "host">, terminal?: AgentRef) =>
    invokeLocal<void>("open_document", { path, worktree, host, task: terminal?.task, agent: terminal?.agent }),
  revealDocument: (path: string, { worktree, host }: Pick<Task, "worktree" | "host">, terminal?: AgentRef) =>
    invokeLocal<void>("open_document", { path, worktree, host, task: terminal?.task, agent: terminal?.agent, reveal: true }),
  /**
   * A file for the side panel; `path` is relative to `cwd`, else to `terminal`'s folder, else to the task's. `exact`:
   * it is a `DocumentView.path` or from the file tree, not text an agent wrote.
   */
  viewDocument: (
    path: string,
    { worktree, host }: Pick<Task, "worktree" | "host">,
    { cwd, terminal, line, exact }: { cwd?: string; terminal?: AgentRef; line?: number; exact?: boolean } = {},
  ) =>
    invokeLocal<DocumentView>("view_document", {
      path, worktree, cwd, host, task: terminal?.task, agent: terminal?.agent, line, exact,
    }),
  /** `DocumentView.version` of the file as it is now; null when it is gone. */
  documentVersion: (path: string, { worktree, host }: FilePlace) =>
    invokeLocal<string | null>("document_version", { path, worktree, host }),
  /** All of a file `viewDocument` showed, to edit it; null when it can only be shown. */
  readDocument: (path: string, { worktree, host }: FilePlace) =>
    invokeLocal<EditText | null>("read_document", { path, worktree, host }),
  /**
   * Saves an edited file and returns its version now. Fails with `fileChanged` when it is no longer `version`; null
   * writes over whatever is there. `format` is what the file was read with.
   */
  saveDocument: (path: string, { worktree, host }: FilePlace, content: string, version: string | null, format?: string) =>
    invokeLocal<string>("save_document", { path, worktree, host, content, version, format }),
  /** Makes an empty file or a folder, and the folders it is in. */
  createDocument: (path: string, { worktree, host }: FilePlace, folder = false) =>
    invokeLocal<void>("create_document", { path, worktree, host, folder }),
  renameDocument: (path: string, to: string, { worktree, host }: FilePlace) =>
    invokeLocal<void>("rename_document", { path, to, worktree, host }),
  /** Moves a file or folder to the system's trash; a remote host has none. */
  trashDocument: (path: string, { worktree, host }: FilePlace) =>
    invokeLocal<void>("trash_document", { path, worktree, host }),
  /** The folder of the user's notes, made on first use. */
  notesDir: () => invokeLocal<string>("notes_dir"),
  /** The notes, the latest first; with `query`, those whose name or text has it. */
  listNotes: (query: string) => invokeLocal<Note[]>("list_notes", { query }),
  setDefaultReviewer: (agent: string) => invoke<void>("set_default_reviewer", { agent }),
  setDefaultSurface: (surface: Surface) => invoke<void>("set_default_surface", { surface }),
  /** 版本，数据和配置文件在哪里。 */
  /** 检查 Duolo 和各个 Agent 有没有新版本，要联网，几秒。 */
  checkUpdates: () => invoke<Updates>("check_updates"),
  /** 后台已经查到的新版本。 */
  pendingUpdate: () => invoke<AppUpdate | null>("pending_update"),
  /** 下载、校验、安装新版本，结束所有 Agent 并重启；成功时不会返回。 */
  installUpdate: () => invoke<void>("install_update"),
  autoCheckUpdates: () => invoke<boolean>("auto_check_updates"),
  setAutoCheckUpdates: (on: boolean) => invoke<void>("set_auto_check_updates", { on }),
  /** Whether a new task gets a git worktree and a branch of its own; on when never set. */
  worktreeForNewTasks: () => invoke<boolean>("worktree_for_new_tasks"),
  setWorktreeForNewTasks: (on: boolean) => invoke<void>("set_worktree_for_new_tasks", { on }),
  /** Where new worktrees, quick tasks, projects and clones go. */
  storageLocation: () => invoke<StorageLocation>("storage_location"),
  /** `dir` null: back to the usual places. A folder Duolo can't write to is refused. */
  setStorageLocation: (dir: string | null) => invoke<StorageLocation>("set_storage_location", { dir }),
  agentUpdates: () => invoke<AgentUpdates>("agent_updates"),
  dismissAgentUpdate: (agent: string, version: string, unreachable = false) =>
    invoke<void>("dismiss_agent_update", { agent, version, unreachable }),
  checkAgentUpdates: () => invoke<boolean>("check_agent_updates"),
  setCheckAgentUpdates: (on: boolean) => invoke<void>("set_check_agent_updates", { on }),
  appInfo: () => invoke<{ version: string; dataDir: string; configFile: string }>("app_info"),
  /** A terminal in a folder; on a remote `host`, a shell there. */
  openTerminal: (path: string, host?: string) =>
    host ? invokeLocal<void>("host_open_terminal", { host, path }) : invokeLocal<void>("open_terminal", { path }),
  /** 剪贴板里的文件或图片对应的路径（复制的图片先存成临时 PNG）；只有文字时为空。 */
  /** For a remote task, paths its agent can read: files are uploaded to its host. */
  clipboardPaths: (task?: number) => {
    const on = task === undefined ? null : taskOn(task);
    return on ? invokeLocal<string[]>("host_clipboard_paths", { host: on.host }) : invokeLocal<string[]>("clipboard_paths");
  },
  /** 用默认浏览器打开网址（只打开 http / https）。 */
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  /** Whether the site can't be shown in a frame; fails when nothing answers there. */
  refusesFrames: (url: string) => invoke<boolean>("refuses_frames", { url }),
  linkStatus: () => invoke<LinkStatus>("link_status"),
  linkPhones: () => invoke<PhoneView[]>("link_phones"),
  linkHidePreviews: (hide?: boolean) => invoke<boolean>("link_hide_previews", { hide }),
  linkPair: () => invoke<Pairing>("link_pair"),
  /** The QR code that installs the phone app; null when this computer has no server. */
  linkInstallCode: () => invoke<InstallCode | null>("link_install_code"),
  linkUnpair: (id: string) => invoke<void>("link_unpair", { id }),
  /** Pauses or resumes remote control from phones. */
  setLinkPaused: (paused: boolean) => invoke<void>("set_link_paused", { paused }),
  linkLocalhost: () => invoke<boolean>("link_localhost"),
  setLinkLocalhost: (on: boolean) => invoke<void>("set_link_localhost", { on }),
  linkTerminal: () => invoke<boolean>("link_terminal"),
  setLinkTerminal: (on: boolean) => invoke<void>("set_link_terminal", { on }),
  /** 连上服务器开始录音；`task` 用来带上热词和最近的对话。 */
  /** Recording is always this computer's; for a remote task the desktop asks its host for the task's words. */
  voiceStart: (onCapture: (active: boolean) => void, task?: number, project?: string) => {
    const channel = new Channel<boolean>();
    channel.onmessage = onCapture;
    return invokeLocal<void>("voice_start", { task, project, onCapture: channel });
  },
  voiceStopCapture: () => invokeLocal<void>("voice_stop_capture"),
  voiceCancel: () => invokeLocal<void>("voice_cancel"),
  voiceStatus: () => invoke<VoiceStatus>("voice_status"),
  getVoiceSettings: () => invoke<VoiceSettings>("get_voice_settings"),
  setVoiceSettings: (voice: VoiceSettings) => invoke<void>("set_voice_settings", { voice }),
  voiceKeyStatus: () => invoke<VoiceKeyStatus>("voice_key_status"),
  openSystemSettings: (pane: SettingsPane) => invoke<void>("open_system_settings", { pane }),
  pathReadable: (path: string) => invokeLocal<boolean>("path_readable", { path }),
  requestSystemPermission: (pane: "microphone" | "notifications" | "accessibility") =>
    invoke<NotificationSettings["permission"]>("request_system_permission", { pane }),
  notificationSettings: () => invoke<NotificationSettings>("notification_settings"),
  setNotificationSettings: (prefs: NotificationPrefs) => invoke<void>("set_notification_settings", { prefs }),
  /** 右侧正在显示的任务：窗口在前台时，这些任务不发系统通知。 */
  setViewing: (tasks: number[]) => invoke<void>("set_viewing", { tasks }),
  voiceFinish: () => invokeLocal<VoiceResult>("voice_finish"),
  /** Quits as remembered, or asks with the system's dialog. */
  requestFullQuit: () => invoke<void>("request_full_quit"),
  /** Quits; `stop`: every agent stops, otherwise those that can go on do. `remember` makes it the answer from now on. */
  quit: (stop: boolean, remember = false) => invoke<void>("quit", { stop, remember }),
  quitOptions: (showDialog = false) => invoke<QuitOptions>("quit_options", { showDialog }),
  /** Keeps running in the background without a window; `remember` makes it the answer from now on. */
  goBackground: (remember = false) => invoke<void>("go_background", { remember }),
  setOnQuit: (choice: OnQuit | null) => invoke<void>("set_on_quit", { choice }),
  backgroundSettings: () => invoke<BackgroundSettings>("background_settings"),
  /** Starts Duolo in the background at login (also records that we asked). */
  setLaunchAtLogin: (on: boolean) => invoke<void>("set_launch_at_login", { on }),
  nextDesktopPrompt: () => invoke<DesktopPrompt | null>("next_desktop_prompt"),
  requestPluginConsent: (id: string, fingerprint: string | null) => invoke<void>("request_plugin_consent", { id, fingerprint }),
  finishPluginConsent: (id: string, fingerprint: string | null) => invoke<void>("finish_plugin_consent", { id, fingerprint }),
  setLoginAsked: () => invoke<void>("set_login_asked"),
  setKeepAwake: (on: boolean) => invoke<void>("set_keep_awake", { on }),
  usageSharing: () => invoke<UsageSharing>("usage_sharing"),
  setShareUsage: (on: boolean) => invoke<void>("set_share_usage", { on }),
  /** Whether Duolo quit during the first-run guide. */
  firstRunUnfinished: () => invoke<boolean>("first_run_unfinished"),
  /** The first-run guide opened (false), or was left or isn't needed: usage statistics wait for that. */
  setFirstRunOver: (over: boolean) => invoke<void>("set_first_run_over", { over }),
  offlineSummary: () => invoke<OfflineSummary>("offline_summary"),

  /** WSL on this computer, from the registry (nothing elsewhere; nothing is started). */
  wslDetect: () => invokeLocal<WslDetected>("wsl_detect"),
  /** Adds a WSL distro as a host and connects it; returns its id (`wsl:<distro>`). */
  hostAddWsl: (distro: string) => invokeLocal<string>("host_add_wsl", { distro }),
  /** Disconnects a remote host and takes it off the list; its projects stay on it. */
  hostRemove: (host: string) => invokeLocal<void>("host_remove", { host }),
  hostReconnect: (host: string) => invokeLocal<void>("host_reconnect", { host }),
  /** The names in the user's `~/.ssh/config`. */
  sshNames: () => invokeLocal<string[]>("ssh_names"),
  /**
   * Adds a server as a host and connects it, or connects it another way; returns its id (`ssh:<user@host>`). `mode`
   * null: the one it has, for a server that is listed already.
   */
  hostAddSsh: (target: string, mode: SshMode | null) =>
    invokeLocal<string>("host_add_ssh", { target, mode }).then((host) => {
      if (mode) setHostMode(host, mode);
      return host;
    }),
  /** Answers a `host-question`; null when the user closed it. */
  hostAnswer: (id: number, answer: string | null) => invokeLocal<void>("host_answer", { id, answer }),
  /** Replaces the older Duolo on a server; its agents are interrupted and resume. */
  hostUpdate: (host: string) => invokeLocal<void>("host_update", { host }),
  /** Stops every agent on a server and disconnects. */
  hostStopAgents: (host: string) => invokeLocal<void>("host_stop_agents", { host }),
  /** Servers waiting to be connected again are tried now. */
  hostsTryNow: () => invokeLocal<void>("hosts_try_now"),
  /** Opens a port of the server's `localhost` on this computer; returns the port here. */
  hostForward: (host: string, port: number) => invokeLocal<number>("host_forward", { host, port }),
  /** A server's forwarded ports: each on it, and the one here. */
  hostForwards: (host: string) => invokeLocal<[number, number][]>("host_forwards", { host }),
  hostEndForward: (host: string, port: number) => invokeLocal<void>("host_end_forward", { host, port }),
  hostOpenVscode: (host: string, path: string) => invokeLocal<void>("host_open_vscode", { host, path }),
  /** The end of a remote host's own log. */
  hostLog: (host: string) => invokeLocal<string>("host_log", { host }),

  /** Receive the specified session's history followed by its live output. */
  attach(r: AgentRef, session: number, onData: (bytes: Uint8Array) => void) {
    const channel = new Channel<ArrayBuffer | number[]>();
    channel.onmessage = (data) => onData(data instanceof ArrayBuffer ? new Uint8Array(data) : Uint8Array.from(data));
    return attachRemote(r.task, r.agent, session, channel) ?? invokeLocal<void>("attach", { ...r, session, onData: channel });
  },

  /**
   * Installs or updates an agent, or signs in to an account, in a terminal of its own; returns which run this is
   * (it ends with a `setup-exit` event carrying that number). Signing in, `account` is the account to sign in to, or
   * `new` to add one, and the `account` returned is the new account's folder; `signsIn` is the account being signed in to.
   * `chatLogin` runs the sign-in method `chat.method` that task `chat.task`'s chat-mode writer offered; `fix` has
   * agent `helper` install it.
   */
  setupStart(
    agent: string,
    step: SetupStep,
    account: string | undefined,
    rows: number,
    cols: number,
    onData: (bytes: Uint8Array) => void,
    chat?: { task: number; method: string },
    helper?: string,
  ) {
    const channel = new Channel<ArrayBuffer | number[]>();
    channel.onmessage = (data) => onData(data instanceof ArrayBuffer ? new Uint8Array(data) : Uint8Array.from(data));
    return invoke<{ run: number; account: string | null; signsIn?: string }>("setup_start", {
      agent,
      step,
      account: account ?? null,
      task: chat?.task ?? null,
      method: chat?.method ?? null,
      helper: helper ?? null,
      rows,
      cols,
      onData: channel,
    });
  },
  /** 现在登录了没有（`account` 没有时是默认账号），不知道时为 null。 */
  setupSignedIn: (agent: string, account?: string) =>
    invoke<boolean | null>("setup_signed_in", { agent, account: account ?? null }),
  /** 一种 Agent 的账号和登录状态（要查一会儿）。 */
  /** An agent's accounts; with a remote `task`, those on its host (a WSL distro has its own sign-ins). */
  agentAccounts: (agent: string, task?: number) => onHostOf<AgentAccount[]>(task, "agent_accounts", { agent }),
  /** The models an agent offers with an account; `refresh` other than `never` may list them again (seconds). */
  agentModels: (agent: string, account: string | null, refresh: "never" | "stale" | "now", task?: number) =>
    onHostOf<AgentModels>(task, "agent_models", { agent, account, refresh }),
  chooseAccount: (agent: string, id: string, task?: number) => onHostOf<void>(task, "choose_account", { agent, id }),
  /** Names an account; an empty name goes back to who is signed in. */
  renameAccount: (agent: string, id: string, name: string) => invoke<void>("rename_account", { agent, id, name }),
  pauseAccount: (agent: string, id: string, paused: boolean) => invoke<void>("pause_account", { agent, id, paused }),
  /** Puts an agent's accounts in this order, which is also the one they are switched in. */
  orderAccounts: (agent: string, ids: string[]) => invoke<void>("order_accounts", { agent, ids }),
  /** One added in Duolo is deleted; another sign-in is only taken off the list (`restoreAccounts`). */
  removeAccount: (agent: string, id: string) => invoke<void>("remove_account", { agent, id }),
  /** Saves values for reading an account's usage, by name; null deletes one. */
  setUsageKeys: (agent: string, id: string, keys: Record<string, string | null>) => invoke<void>("set_usage_keys", { agent, id, keys }),
  /** How many were taken off the list and can be brought back. */
  removedAccounts: (agent: string) => invoke<number>("removed_accounts", { agent }),
  restoreAccounts: (agent: string) => invoke<void>("restore_accounts", { agent }),
  /** The account was signed in in the setup dialog: switching may use it again. */
  accountSignedIn: (agent: string, id: string) => invoke<void>("account_signed_in", { agent, id }),
  /** The user was in the agent to use a reset (`SetupStep` `limitReset`): what waits for the account goes on if so. */
  limitResetUsed: (agent: string, id: string) => invoke<boolean>("limit_reset_used", { agent, id }),
  /** Spends one of the account's usage-limit resets (Codex's); what it did. */
  resetUsageLimit: (agent: string, id: string) =>
    invoke<"reset" | "nothingToReset" | "noCredit">("reset_usage_limit", { agent, id }),
  /** Which account features built-in plugins supply are on. */
  accountPlugins: () => invoke<AccountPlugins>("account_plugins"),
  /** The tokens the agents used in the last `days` days, days starting at this computer's midnight. The first read of
   *  the agents' records can take a while. */
  tokenUsage: (days: number) =>
    invoke<TokenReport>("token_usage", { days, offset: -new Date().getTimezoneOffset() }),
  autoSwitchAccount: () => invoke<boolean | null>("auto_switch_account"),
  /** 任务现在用的账号的额度；不支持、查不到时为 null。后端按账号缓存，过一两分钟重新查。 */
  reportedUsage: () => invoke<ProviderUsage[]>("reported_usage"),
  accountUsage: (task: number, force = false) => invoke<AccountUsage | null>("account_usage", { task, force }),
  agentUsage: (agent: string, force = false, task?: number) =>
    onHostOf<AccountUsage[]>(task, "agent_usage", { agent, force }),
  setAutoSwitchAccount: (on: boolean) => invoke<void>("set_auto_switch_account", { on }),
  /** 换账号时上下文太大就开新会话接着做（默认开着）。 */
  freshSessionOnSwitch: () => invoke<boolean>("fresh_session_on_switch"),
  setFreshSessionOnSwitch: (on: boolean) => invoke<void>("set_fresh_session_on_switch", { on }),
  setupWrite: (data: string) => invoke<void>("setup_write", { data }),
  setupResize: (rows: number, cols: number) => invoke<void>("setup_resize", { rows, cols }),
  setupStop: () => invoke<void>("setup_stop"),
  /** What to paste into the user's own AI so it can help install `agent` (what failed, this computer). */
  setupAiPrompt: (agent: string) => invoke<string>("setup_ai_prompt", { agent }),
  /** Opens the desktop app that shares `agent`'s account (`Check.app`). */
  openAgentApp: (agent: string) => invoke<void>("open_agent_app", { agent }),

  /** Returns the current LAN peer-to-peer state snapshot. */
  lanStatus: () => invoke<LanSnapshot>("lan_status"),
  /** Enables or disables LAN networking and returns the updated snapshot. */
  lanSetEnabled: (enabled: boolean) => invoke<LanSnapshot>("lan_set_enabled", { enabled }),
  /** Updates this device's Bot Card profile and allowed project IDs. */
  lanUpdateProfile: (displayName: string, bio: string, allowedProjects: string[]) =>
    invoke<LanSnapshot>("lan_update_profile", { displayName, bio, allowedProjects }),
  /** Generates a single-use Track B pairing invite with QR SVG and 6-digit code. */
  lanCreateInvite: () => invoke<LanInviteView>("lan_create_invite"),
  /** Redeems a peer's Track B invite payload (and optional 6-digit code). */
  lanRedeemInvite: (payload: string, code?: string) =>
    invoke<LanSnapshot>("lan_redeem_invite", { payload, code: code ?? null }),
  /** Initiates a Track A pair request and returns the 6-digit SAS challenge. */
  lanRequestPair: (peerId: string, addr: string) =>
    invoke<LanPairingChallenge>("lan_request_pair", { peerId, addr }),
  /** Accepts or rejects an incoming Track A pair request. */
  lanRespondPair: (requestId: string, accept: boolean) =>
    invoke<LanSnapshot>("lan_respond_pair", { requestId, accept }),
  /** Manually updates a paired peer's reachable address (`ip:port`). */
  lanUpdatePeerAddr: (peerId: string, addr: string) =>
    invoke<LanSnapshot>("lan_update_peer_addr", { peerId, addr }),
  /** Unpairs and revokes a paired peer immediately. */
  lanUnpair: (peerId: string) => invoke<LanSnapshot>("lan_unpair", { peerId }),
  /** Sends an end-to-end encrypted LAN message (`chat`, `ask`, `reply`). */
  lanSendMessage: (
    peerId: string,
    kind: LanExchangeKind,
    text: string,
    projectId?: string | null,
    replyToId?: string | null,
  ) =>
    invoke<LanExchangeView>("lan_send_message", {
      peerId,
      kind,
      text,
      projectId: projectId ?? null,
      replyToId: replyToId ?? null,
    }),
  /** Sends an end-to-end encrypted file to a paired peer. */
  lanSendFile: (peerId: string, path: string) => invoke<LanExchangeView>("lan_send_file", { peerId, path }),
  /** Triggers isolated read-only Bot triage on an inbound LAN exchange. */
  lanInvestigateExchange: (exchangeId: string) =>
    invoke<LanExchangeView>("lan_investigate_exchange", { exchangeId }),
  /** Sends the human-reviewed draft reply for an inbound LAN exchange. */
  lanSendDraftReply: (exchangeId: string, text: string) =>
    invoke<LanExchangeView>("lan_send_draft_reply", { exchangeId, text }),
  /** Dismisses an inbound LAN exchange from Pending review. */
  lanDismissExchange: (exchangeId: string) => invoke<LanSnapshot>("lan_dismiss_exchange", { exchangeId }),
};

