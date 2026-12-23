// Fallback for a fresh window. A temporary dismissal keeps the full form and its attachments mounted.
// Only the latest text and its linked issue are written to local storage.
import type { IssueDraft, NewTaskOptions, Project } from "./api";
import { writerOf } from "./format";
import { QUICK } from "./quick";

/** An empty prompt does not make a task with pinned launch settings interchangeable with a fresh one. */
export function reusableTask(project: Project | undefined, prompt: string, opts: NewTaskOptions, worktree?: boolean | null) {
  if (!project || prompt || opts.images?.length || opts.issue || opts.base || opts.branch ||
      opts.model || opts.account != null || opts.permission || opts.dir || opts.repos?.length) return;
  const norm = (path: string) => path.replace(/\\/g, "/");
  return project.tasks.find((task) => {
    if (!task.untitled || task.model || task.modelControls?.effort || task.account != null || task.permission || task.checkouts?.length) return false;
    // With a repository chosen, a blank task made the other way round (the worktree switch) is not what a new task
    // would be now.
    if (opts.repo && worktree != null && task.inPlace === worktree) return false;
    const repo = task.repo ? `${project.root}/${task.repo}` : project.root;
    const writer = writerOf(task);
    return (!opts.repo || norm(opts.repo) === norm(repo)) &&
      (!opts.writer || writer?.kind === opts.writer) &&
      (!opts.surface || writer?.surface === opts.surface);
  });
}

export interface TaskPanelState {
  project: string;
  root: string;
  visible: boolean;
  key: number;
  /** Text to start the request with (⌘K's "New task: …"); `n` tells one seed from the next. */
  seed?: { text: string; n: number };
}

/** The sidebar and Add Project change the destination of the same live draft. A reused project id
 * with a different root must never inherit a draft from the old folder. */
export function openTaskPanel(
  panel: TaskPanelState | null, projects: Project[], requested: string | undefined, fallback: string | null, key: number,
): TaskPanelState | null {
  const valid = panel && (panel.project === QUICK || projects.some((p) => p.id === panel.project && p.root === panel.root));
  const id = requested ?? (valid ? panel.project : fallback);
  // A quick task, asked for or the only kind there is without a project.
  if (id === QUICK || (id == null && projects.length === 0)) {
    return { project: QUICK, root: "", visible: true, key: valid && panel.project === QUICK ? panel.key : key };
  }
  const target = projects.find((p) => p.id === id);
  if (!target) return panel;
  return { project: target.id, root: target.root, visible: true, key: valid ? panel.key : key };
}

/** Apply a completed project addition only to the draft that requested it, preserving its React key. */
export function selectAddedProject(panel: TaskPanelState | null, key: number, project: Project) {
  if (!panel?.visible || panel.key !== key) return panel;
  return { ...panel, project: project.id, root: project.root };
}

export interface NewTaskDraft {
  /** The project it's for (`newTaskDraftKey`). */
  project: string;
  text: string;
  /** The issue the text was filled from: its repo, and the text it filled in (later typing is the user's own). */
  issue?: { repo: string; draft: IssueDraft; filled: string } | null;
}

const KEY = "duolo.newTaskDraft";

/**
 * Which project a draft is for: a project's id is its folder's name (with its host's), free again once it's removed,
 * so its folder too.
 */
export function newTaskDraftKey(project: { id: string; root: string }): string {
  return `${project.id}\n${project.root}`;
}

/** The draft, as far as it still reads: an issue that doesn't is left off, the text kept. */
export function readNewTaskDraft(): NewTaskDraft | null {
  let draft: Partial<NewTaskDraft> | null;
  try {
    draft = JSON.parse(localStorage.getItem(KEY) ?? "null");
  } catch {
    // Storage unavailable or unreadable: no draft.
    return null;
  }
  if (typeof draft?.project !== "string" || typeof draft.text !== "string" || !draft.text.trim()) return null;
  const issue = draft.issue;
  const ref = issue?.draft?.issue;
  const linked =
    typeof issue?.repo === "string" &&
    typeof issue.filled === "string" &&
    typeof issue.draft?.prompt === "string" &&
    typeof issue.draft.branchLabel === "string" &&
    typeof ref?.number === "number" &&
    typeof ref.url === "string" &&
    typeof ref.title === "string";
  return { project: draft.project, text: draft.text, issue: linked ? issue : null };
}

/** Keeps `draft`; a blank one (or null) is no draft. */
export function saveNewTaskDraft(draft: NewTaskDraft | null) {
  try {
    if (draft?.text.trim()) localStorage.setItem(KEY, JSON.stringify(draft));
    else localStorage.removeItem(KEY);
  } catch {
    // Not kept this time; the panel still works.
  }
}

/**
 * Takes the draft away while the task is created from it; the returned function puts it back when that failed,
 * unless another one was written in the meantime.
 */
export function takeNewTaskDraft(draft: NewTaskDraft): () => void {
  saveNewTaskDraft(null);
  return () => {
    if (!readNewTaskDraft()) saveNewTaskDraft(draft);
  };
}
