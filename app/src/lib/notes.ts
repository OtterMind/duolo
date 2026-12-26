// The notes page: what it opens next, and the files elsewhere that were opened there.

import { parentOf } from "./filePaths";
import { unsavedOf, type Place } from "./unsaved";

/** What the page is asked to do when it is opened: from the search, a shortcut or its own buttons. */
export type NotesRequest = { do: "new" } | { do: "open"; path: string };

let request: NotesRequest | null = null;
const EVENT = "duolo:notes";

export function requestNotes(next: NotesRequest) {
  request = next;
  window.dispatchEvent(new Event(EVENT));
}

export function onNotesRequest(handle: (request: NotesRequest) => void) {
  const take = () => {
    const next = request;
    request = null;
    if (next) handle(next);
  };
  take();
  window.addEventListener(EVENT, take);
  return () => window.removeEventListener(EVENT, take);
}

const KEY = "duolo.notes.files";
const KEPT = 20;

/** Files outside the notes' folder, by absolute path, the latest opened first. */
export function openedFiles(): string[] {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(saved) ? saved.filter((path) => typeof path === "string") : [];
  } catch {
    return [];
  }
}

/** Keeps the latest, and any with unsaved changes: nothing else would show there are some. */
export function saveOpenedFiles(paths: string[]) {
  const kept = paths.filter((path, i) => i < KEPT || unsavedOf(placeOf(path), path));
  try {
    localStorage.setItem(KEY, JSON.stringify(kept));
  } catch {
    // Storage unavailable: the list lasts while the page is open.
  }
}

/** Such a file's place: its own folder, so a page's images next to it load. */
export const placeOf = (path: string): Place => {
  const folder = parentOf(path);
  // The top folder: `/`, `C:\`.
  return { worktree: !folder ? "/" : /^[A-Za-z]:$/.test(folder) ? `${folder}\\` : folder };
};

/** A new note's file name, from the time: its first line is the title shown. `taken`: names in use. */
export function noteName(now: Date, taken: (name: string) => boolean): string {
  const two = (n: number) => String(n).padStart(2, "0");
  const stem = `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}-${two(now.getHours())}${two(now.getMinutes())}`;
  for (let n = 1; ; n++) {
    const name = n === 1 ? `${stem}.md` : `${stem}-${n}.md`;
    if (!taken(name)) return name;
  }
}
