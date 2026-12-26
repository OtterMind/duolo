// What is typed in each task's input and not sent yet, kept across restarts of Duolo (text only).

const KEY = "duolo.taskDrafts";
/** Typing saves at most this often (ms). */
const SAVE_AFTER = 400;

const drafts = new Map<number, string>(load());
let timer: ReturnType<typeof setTimeout> | undefined;

function load(): [number, string][] {
  try {
    const saved = Object.entries(JSON.parse(localStorage.getItem(KEY) ?? "{}") as Record<string, unknown>);
    return saved.flatMap(([task, text]) => (typeof text === "string" ? [[Number(task), text] as [number, string]] : []));
  } catch {
    return [];
  }
}

export function flushDrafts() {
  clearTimeout(timer);
  timer = undefined;
  try {
    if (drafts.size > 0) localStorage.setItem(KEY, JSON.stringify(Object.fromEntries(drafts)));
    else localStorage.removeItem(KEY);
  } catch {
    // Storage full or off: they still last while Duolo runs.
  }
}

window.addEventListener("pagehide", flushDrafts);

export const draftOf = (task: number) => drafts.get(task) ?? "";

export function setDraft(task: number, text: string) {
  if (draftOf(task) === text) return;
  if (text) drafts.set(task, text);
  else drafts.delete(task);
  // Sent or cleared: at once, so it doesn't come back after a crash.
  if (!text) flushDrafts();
  else timer ??= setTimeout(flushDrafts, SAVE_AFTER);
}

/** Tests only: start every test without the drafts of the previous one, or as after a restart (`reload`). */
export function resetDrafts({ reload = false } = {}) {
  if (reload) flushDrafts();
  drafts.clear();
  if (reload) load().forEach(([task, text]) => drafts.set(task, text));
  else flushDrafts();
}
