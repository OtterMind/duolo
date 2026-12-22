import type { Agent, Finding, Project, Review, Snapshot, Status, Task, TaskState } from "./api";
import type { MessageKey } from "../i18n";

const SIDEBAR_META_STATES = new Set<TaskState>([
  "needs_you",
  "issues",
  "review_failed",
  "crashed",
  "writing",
  "reviewing",
]);

/** Compact repository badge shown on the right of a sidebar task row. */
export function sidebarRepoTag(task: Pick<Task, "repo" | "checkouts">): string {
  if (task.checkouts && task.checkouts.length > 1) {
    const primary = task.repo || task.checkouts[0].name;
    return `${primary} +${task.checkouts.length - 1}`;
  }
  return task.repo;
}

/** Show the state label in the sidebar metadata row only for in-place tasks or active/attention/error states. */
export function showSidebarState(task: Pick<Task, "inPlace" | "state">): boolean {
  return task.inPlace || SIDEBAR_META_STATES.has(task.state);
}

/** Agent 状态对应的文案键。 */
export const statusKey = (s: Status) => `status.${s}` as MessageKey;


export const isLive = (s: Status) => s === "running" || s === "needs_input" || s === "idle";

/** 任务的汇总状态：有一个等你就是等你，否则有一个在跑就是运行中。 */
export function taskStatus(task: Task): Status {
  const all = task.agents.map((a) => a.status);
  for (const s of ["needs_input", "running", "idle"] as const) {
    if (all.includes(s)) return s;
  }
  return all[0] ?? "not_started";
}

/** 3s / 4m / 2h / 5d */
export function elapsed(fromSecs: number, nowSecs = Date.now() / 1000): string {
  const s = Math.max(0, Math.floor(nowSecs - fromSecs));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
}

export function findTask(snap: Snapshot | null, id: number | null): { task: Task; project: Project } | null {
  if (!snap || id == null) return null;
  for (const project of snap.projects) {
    const task = project.tasks.find((t) => t.id === id);
    if (task) return { task, project };
  }
  return null;
}

export const allTasks = (snap: Snapshot | null): Task[] => snap?.projects.flatMap((p) => p.tasks) ?? [];

/** 你的项目：不含调度 bot 所在的那个（bot 置顶显示，不算项目）。 */
export const userProjects = (snap: Snapshot | null): Project[] =>
  snap?.projects.filter((p) => p.id !== snap.botProject) ?? [];

export const writerOf = (task: Task): Agent | undefined => task.agents.find((a) => a.role === "writer");
export const reviewerOf = (task: Task): Agent | undefined => task.agents.find((a) => a.role === "reviewer");

/** 审阅到了哪一步，侧边栏第二行和审阅面板用。没有审阅过时为 null。 */
export interface ReviewState {
  key: MessageKey;
  n: number;
  tone: "review" | "bad" | "wait" | "pass" | "dim";
}

/** 等写代码的 Agent 处理的：没回应过（包括你说还是要改的）。 */
export const unanswered = (f: Finding) => f.open && !f.reply;
/** Still open to hand to the writer: unanswered, not already sent or queued, and not insisted on. */
export const toSend = (f: Finding) => unanswered(f) && f.decision !== "must_fix" && !f.sent && !f.queued;
/** To fix: P0 and unverified possible blockers, and whatever else was handed back or queued; the rest is optional. */
export const toFix = (f: Finding) => unanswered(f) && (f.blocking || f.sent || !!f.queued || f.decision === "must_fix");
/** 等你决定的：它说不改，你还没表态。 */
export const awaitingYou = (f: Finding) => f.open && !!f.reply && !f.reply.fixed;

export function reviewState(task: Task): ReviewState | null {
  if (task.reviewingSince != null) return { key: "review.metaRunning", n: 0, tone: "review" };
  const r: Review | null = task.review;
  if (!r) return null;
  if (r.staleBase != null) return { key: "review.metaStale", n: 0, tone: "dim" };
  if (!r.ok) return { key: "review.metaFailed", n: 0, tone: "bad" };
  if (r.findings.length === 0) {
    if (r.verdict === "pass") return { key: "review.metaPass", n: 0, tone: "pass" };
    if (r.verdict === "issues") return { key: "review.metaIssues", n: r.issues, tone: "wait" };
    if (r.verdict === "rework") return { key: "review.metaRework", n: 0, tone: "wait" };
    return { key: "review.metaDone", n: 0, tone: "dim" };
  }
  if (r.verdict === "rework" && !r.findings.some((f) => f.sent || f.reply)) {
    return { key: "review.metaRework", n: 0, tone: "wait" };
  }
  const todo = r.findings.filter(toFix).length;
  if (todo > 0) return { key: "review.metaIssues", n: todo, tone: "wait" };
  const decide = r.findings.filter(awaitingYou).length;
  if (decide > 0) return { key: "review.metaDecide", n: decide, tone: "wait" };
  if (r.findings.some((f) => f.reply?.fixed)) return { key: "review.metaReplied", n: 0, tone: "review" };
  return { key: "review.metaSettled", n: 0, tone: "pass" };
}

/** An agent's Markdown summary as one line of plain text: links keep their words, emphasis and code marks go. */
export function plainLine(markdown: string): string {
  return markdown
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/(\*\*|__|`)/g, "")
    .replace(/^\s*(#+|[-*+]|\d+\.)\s+/gm, "")
    .replace(/\s+/g, " ")
    .trim();
}

/** The last part of a path: a folder's or a repository's name. */
export function folderName(path: string): string {
  return path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || path;
}

/** Names as a list in the language shown: "api, web and docs". */
export function listOf(locale: string, names: string[], style: "long" | "narrow" = "long"): string {
  try {
    return new Intl.ListFormat(locale, { style, type: style === "long" ? "conjunction" : "unit" }).format(names);
  } catch {
    return names.join(", ");
  }
}
