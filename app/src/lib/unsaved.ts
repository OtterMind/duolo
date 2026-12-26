// What the user changed in a file and hasn't saved: it outlives the editor that shows it (another tab, another task) and
// Duolo itself, so nothing typed is lost before it is on disk.

import { useSyncExternalStore } from "react";

import { isUnder } from "./filePaths";

/** Where files are: a task's folder, or the notes' (see `api.viewDocument`). */
export interface Place {
  worktree: string;
  host?: string;
}

export interface Unsaved {
  /** Lines joined with `\n`. */
  content: string;
  /** The version of the file these changes were made to; null when it wasn't there. */
  version: string | null;
}

const KEY = "duolo.unsaved:";
/** Typing saves at most this often (ms). */
const SAVE_AFTER = 400;
/** Characters kept over a restart. Drafts and settings use the same storage, which holds about 2.5 million. */
const MAX_KEPT = 1_500_000;
const SEP = "\n";

const files = new Map<string, Unsaved>(load());
/** Changed since they were last stored. */
const stale = new Set<string>();
/** Too much to store: these last only while Duolo runs. */
const notKept = new Set<string>();
const listeners = new Set<() => void>();
const watchers = new Map<string, Set<() => void>>();
/** Grows when a file starts or stops having unsaved changes, not on every key. */
let changes = 0;
let timer: ReturnType<typeof setTimeout> | undefined;

const prefixOf = ({ worktree, host }: Place) => `${host ?? ""}${SEP}${worktree}${SEP}`;

function load(): [string, Unsaved][] {
  try {
    return Object.keys(localStorage)
      .filter((key) => key.startsWith(KEY))
      .flatMap((key) => {
        const file = JSON.parse(localStorage.getItem(key)!) as Partial<Unsaved> | null;
        if (typeof file?.content !== "string") return [];
        return [[key.slice(KEY.length), { content: file.content, version: file.version ?? null }] as [string, Unsaved]];
      });
  } catch {
    return [];
  }
}

function store(key: string, file: Unsaved): boolean {
  let size = file.content.length;
  for (const [other, { content }] of files) if (other !== key && !notKept.has(other)) size += content.length;
  try {
    if (size <= MAX_KEPT) {
      localStorage.setItem(KEY + key, JSON.stringify(file));
      return true;
    }
  } catch {
    // Storage full or off.
  }
  return false;
}

/** Stores what changed. Whether a file is kept can change with it, which is shown. */
function flush() {
  clearTimeout(timer);
  timer = undefined;
  let differs = false;
  for (const key of stale) {
    const file = files.get(key);
    const before = notKept.has(key);
    if (file && store(key, file)) notKept.delete(key);
    else {
      // Also what was stored of it earlier: older text must not come back as the user's.
      try {
        localStorage.removeItem(KEY + key);
      } catch {
        // Storage off: there is nothing in it.
      }
      if (file) notKept.add(key);
      else notKept.delete(key);
    }
    differs ||= before !== notKept.has(key);
  }
  stale.clear();
  if (differs) {
    changes++;
    listeners.forEach((listener) => listener());
  }
}

window.addEventListener("pagehide", flush);

function changed(...keys: string[]) {
  changes++;
  keys.forEach((key) => stale.add(key));
  flush();
  listeners.forEach((listener) => listener());
  keys.forEach((key) => tell(key));
}

const tell = (key: string, by?: () => void) => watchers.get(key)?.forEach((watcher) => watcher !== by && watcher());

/** Hears of each change to a file's unsaved text, also on every key: another pane can show the same file. */
export function watchUnsaved(place: Place, path: string, watcher: () => void) {
  const key = prefixOf(place) + path;
  const of = watchers.get(key) ?? new Set();
  watchers.set(key, of.add(watcher));
  return () => {
    of.delete(watcher);
    if (of.size === 0 && watchers.get(key) === of) watchers.delete(key);
  };
}

export const unsavedOf = (place: Place, path: string) => files.get(prefixOf(place) + path);

/** Whether a file's unsaved changes are still there after a restart. */
export const isKept = (place: Place, path: string) => !notKept.has(prefixOf(place) + path);

/** `by`: the watcher of who changed it, which knows. */
export function setUnsaved(place: Place, path: string, file: Unsaved, by?: () => void) {
  const key = prefixOf(place) + path;
  const known = files.has(key);
  files.set(key, file);
  if (!known) return changed(key);
  stale.add(key);
  timer ??= setTimeout(flush, SAVE_AFTER);
  tell(key, by);
}

export function dropUnsaved(place: Place, path: string) {
  const key = prefixOf(place) + path;
  if (files.delete(key)) changed(key);
}

/** The files in `place` with unsaved changes; with `under`, that file or those in that folder. */
export function unsavedIn(place: Place, under?: string): string[] {
  const prefix = prefixOf(place);
  const paths = [...files.keys()].filter((key) => key.startsWith(prefix)).map((key) => key.slice(prefix.length));
  return under === undefined ? paths : paths.filter((path) => isUnder(path, under));
}

/** A file or folder got another name: its unsaved changes go with it. */
export function moveUnsaved(place: Place, from: string, to: string) {
  const prefix = prefixOf(place);
  const moved = unsavedIn(place, from);
  for (const path of moved) {
    const key = prefix + path;
    files.set(prefix + to + path.slice(from.length), files.get(key)!);
    files.delete(key);
  }
  if (moved.length > 0) changed(...moved.flatMap((path) => [prefix + path, prefix + to + path.slice(from.length)]));
}

export function dropAllUnsaved(place: Place, under?: string) {
  const paths = unsavedIn(place, under);
  const keys = paths.map((path) => prefixOf(place) + path);
  keys.forEach((key) => files.delete(key));
  if (keys.length > 0) changed(...keys);
}

/** Draws again when a file starts or stops having unsaved changes. */
export function useUnsaved() {
  useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => changes,
  );
}

/** Tests only: start without what the previous one left, or as after a restart (`reload`). */
export function resetUnsaved({ reload = false } = {}) {
  if (reload) flush();
  else files.forEach((_, key) => localStorage.removeItem(KEY + key));
  clearTimeout(timer);
  timer = undefined;
  files.clear();
  stale.clear();
  notKept.clear();
  if (reload) load().forEach(([key, file]) => files.set(key, file));
  changes++;
  listeners.forEach((listener) => listener());
}
