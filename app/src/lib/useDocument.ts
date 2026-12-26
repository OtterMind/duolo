// One file on screen: read, kept in step with the disk, edited and saved. Shared by the Files tab and the notes page.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";

import { errorCode } from "../i18n";
import { api, type DocumentView, type EditText } from "./api";
import { previewUrl } from "./platform";
import { dropUnsaved, isKept, setUnsaved, unsavedOf, useUnsaved, watchUnsaved, type Place } from "./unsaved";
import type { ViewerPrefs } from "./viewerPrefs";

/** With `autosave`, how long after the last key (ms). */
const AUTOSAVE_AFTER = 800;
/** The preview beside the source follows the typing after this (ms). */
const PREVIEW_AFTER = 200;

/** Markdown is drawn whole at once, so only this much of a long file. */
const PREVIEW_LINES = 2000;
const PREVIEW_CHARS = 512 * 1024;

/** The beginning of `text` a preview shows; `total` is 0 when that is all of it. */
function headOf(text: string): { text: string; lines: number; total: number } {
  let end = 0;
  let lines = 0;
  while (lines < PREVIEW_LINES) {
    const next = text.indexOf("\n", end);
    if (next < 0 ? text.length <= PREVIEW_CHARS : false) return { text, lines: 0, total: 0 };
    if (next < 0 || next > PREVIEW_CHARS) break;
    end = next + 1;
    lines++;
  }
  if (end === text.length) return { text, lines: 0, total: 0 };
  // One line longer than that: cut in its middle.
  const head = lines === 0 ? text.slice(0, PREVIEW_CHARS) : text.slice(0, end);
  return { text: head, lines: Math.max(lines, 1), total: text.split("\n").length };
}

export type Mode = "preview" | "source" | "both";

/** Saves in the order they were asked for, a file's one after another: each needs the version the last one made. */
const saving = new Map<string, Promise<unknown>>();

const keyOf = (place: Place, path: string | null) => `${place.host ?? ""}\n${place.worktree}\n${path}`;

/** Hear of a file's saves, whoever asked for them, before its changes stop being unsaved. */
const savers = new Map<string, Set<(saved: EditText) => void>>();

function watchSaves(key: string, watcher: (saved: EditText) => void) {
  const of = savers.get(key) ?? new Set();
  savers.set(key, of.add(watcher));
  return () => {
    of.delete(watcher);
    if (of.size === 0 && savers.get(key) === of) savers.delete(key);
  };
}

/** `any`: also when the file isn't the one the changes were made to anymore. `gone`: there should be no file. */
export type Over = "any" | "gone";

/** Writes a file's unsaved changes; false when there were none. */
export function saveDocument(place: Place, path: string, over?: Over): Promise<boolean> {
  const key = keyOf(place, path);
  const write = async () => {
    const file = unsavedOf(place, path);
    if (!file) return false;
    const known = over === "any" ? null : over === "gone" ? "" : (file.version ?? "");
    const version = await api.saveDocument(path, place, file.content, known);
    savers.get(key)?.forEach((watcher) => watcher({ content: file.content, version }));
    const now = unsavedOf(place, path);
    // Typed on while it was written: still unsaved, but made to this version now.
    if (now && now.content !== file.content) setUnsaved(place, path, { content: now.content, version });
    else dropUnsaved(place, path);
    return true;
  };
  const done = (saving.get(key) ?? Promise.resolve()).catch(() => {}).then(write);
  saving.set(key, done);
  const forget = () => saving.get(key) === done && saving.delete(key);
  done.then(forget, forget);
  return done;
}

/** Ends when the save of a file under way does, if any. */
export const savingOf = (place: Place, path: string): Promise<unknown> => (saving.get(keyOf(place, path)) ?? Promise.resolve()).catch(() => {});

const isSaving = (place: Place, path: string) => saving.has(keyOf(place, path));

export interface DocumentOptions {
  place: Place;
  path: string | null;
  line?: number;
  /** Counts the times a file was opened from outside: the same line is gone to again. */
  opened?: number;
  /** Just made, to be written in: its editor shows, whatever its kind was last shown as. */
  fresh?: boolean;
  /** Changes when files in `place` may have. */
  stamp: string;
  prefs: ViewerPrefs;
  setPrefs(patch: Partial<ViewerPrefs>): void;
  autosave?: boolean;
  /** The user changed the file for the first time since it was saved. */
  onEdited?(path: string): void;
  onSaved?(path: string): void;
  onError(err: unknown): void;
}

export type OpenDocument = ReturnType<typeof useDocument>;

export function useDocument(options: DocumentOptions) {
  const { place, path, stamp, prefs, setPrefs, autosave } = options;
  useUnsaved();
  const [line, setLine] = useState(options.line);
  const [file, setFile] = useState<DocumentView | null>(null);
  /** The file on disk, whole; null when it can only be shown. */
  const [disk, setDisk] = useState<EditText | null>(null);
  /** The file those two are; for a moment after switching it isn't the one to show. */
  const [loaded, setLoaded] = useState("");
  const loadedRef = useRef(loaded);
  loadedRef.current = loaded;
  /** The line `file` was read for: a long file's part depends on it. */
  const [readLine, setReadLine] = useState<number>();
  /** For this file only: a link to a line shows the source, whatever its kind was last shown as. */
  const [sourceOnce, setSourceOnce] = useState(options.line !== undefined || !!options.fresh);
  const [reading, setReading] = useState(false);
  const [reloads, setReloads] = useState(0);
  const [comparing, setComparing] = useState(false);
  const [live, setLive] = useState<string | null>(null);
  /** The file isn't there, or can't be read. */
  const [gone, setGone] = useState(false);
  /** Grows when the text changed other than by typing here, as in another pane that shows the file. */
  const [outside, setOutside] = useState(0);
  /** Said to the user once, not each time it is read again. */
  const told = useRef("");
  const latest = useRef(0);
  const timers = useRef<{ save?: number; live?: number }>({});
  const latestOptions = useRef(options);
  latestOptions.current = options;

  // Another file, or the same one opened from outside again.
  const shown = keyOf(place, path);
  const shownRef = useRef(shown);
  shownRef.current = shown;
  useEffect(() => {
    setLine(options.line);
    setSourceOnce(options.line !== undefined || !!latestOptions.current.fresh);
  }, [shown, options.opened, options.line]);
  useEffect(() => {
    setComparing(false);
    setLive(null);
  }, [shown]);

  const reload = useCallback(() => setReloads((n) => n + 1), []);
  const changedOutside = useCallback(() => {
    setOutside((n) => n + 1);
    setLive(null);
  }, []);
  useEffect(() => {
    if (!path) return;
    const unwatch = watchUnsaved(place, path, changedOutside);
    const unwatchSaves = watchSaves(shown, (saved) => {
      // What is being read can be from before the save.
      latest.current++;
      // Drawn before the changes are dropped, or the editor would get the old text for a moment.
      flushSync(() => {
        setDisk(saved);
        setGone(false);
      });
      void savingOf(place, path).then(() => shownRef.current === shown && reload());
    });
    return () => {
      unwatch();
      unwatchSaves();
    };
  }, [shown]);
  /** Reads again, and loads pages and images again even if the file is the same. */
  const [refreshes, setRefreshes] = useState(0);
  const refresh = useCallback(() => {
    setRefreshes((n) => n + 1);
    reload();
  }, [reload]);

  useEffect(() => {
    if (!path) {
      setFile(null);
      setDisk(null);
      setReading(false);
      return;
    }
    const call = ++latest.current;
    setReading(true);
    const read = async () => {
      const view = await api.viewDocument(path, place, { line, exact: true });
      // What fails here can still be shown; undefined then.
      const whole = view.text ? await api.readDocument(path, place).catch(() => undefined) : null;
      return { view, whole };
    };
    void read()
      .then(({ view, whole }) => {
        if (call !== latest.current) return;
        // What was read around a save can be from before it: once more when it is done.
        if (isSaving(place, path)) return void savingOf(place, path).then(() => call === latest.current && reload());
        const known = loadedRef.current === shown;
        setLoaded(shown);
        setFile(view);
        setDisk((before) => (whole !== undefined ? whole : known ? before : null));
        setGone(false);
        told.current = "";
        setReadLine(line);
      })
      .catch((err) => {
        if (call !== latest.current) return;
        setLoaded(shown);
        setDisk(null);
        setGone(true);
        // Removed, with changes that aren't saved: they are still here to save.
        if (unsavedOf(place, path)) setFile({ path, text: null, preview: null, token: null, file: null, version: "" });
        else {
          setFile(null);
          if (told.current !== shown) latestOptions.current.onError(err);
        }
        told.current = shown;
      })
      .finally(() => {
        if (call === latest.current) setReading(false);
      });
  }, [shown, line, stamp, reloads]);

  // Another app may have changed it while Duolo was in the background.
  useEffect(() => {
    window.addEventListener("focus", reload);
    return () => window.removeEventListener("focus", reload);
  }, [reload]);

  const current = path && loaded === shown ? file : null;
  const unsaved = path ? unsavedOf(place, path) : undefined;
  /** Why the changes can't just be saved: the file is another one now, isn't there, or can't be edited anymore. */
  const conflict: "changed" | "gone" | "uneditable" | null =
    !current || !unsaved || isSaving(place, path!)
      ? null
      : disk
        ? unsaved.version !== disk.version
          ? "changed"
          : null
        : gone
          ? "gone"
          : "uneditable";

  const save = useCallback(
    async (over?: Over) => {
      const { place, path, onSaved, onError } = latestOptions.current;
      if (!path) return;
      window.clearTimeout(timers.current.save);
      const key = shownRef.current;
      try {
        const saved = await saveDocument(place, path, over);
        if (saved && shownRef.current === key) setComparing(false);
        if (saved) onSaved?.(path);
      } catch (err) {
        // Shown as a choice above the text rather than as an error.
        if (over || errorCode(err) !== "fileChanged") onError(err);
        if (shownRef.current === key) reload();
      }
    },
    [reload],
  );

  const change = useCallback(
    (content: string) => {
      const { place, path, autosave, onEdited } = latestOptions.current;
      if (!path) return;
      const before = unsavedOf(place, path);
      // Back to what is on disk (undone): nothing to save. Not while a save is under way, which may have changed that.
      if (!isSaving(place, path) && disk && content === disk.content && (!before || before.version === disk.version)) {
        dropUnsaved(place, path);
      } else {
        setUnsaved(place, path, { content, version: before ? before.version : (disk?.version ?? null) }, changedOutside);
        if (!before) onEdited?.(path);
      }
      window.clearTimeout(timers.current.live);
      timers.current.live = window.setTimeout(() => setLive(content), PREVIEW_AFTER);
      if (autosave) {
        window.clearTimeout(timers.current.save);
        timers.current.save = window.setTimeout(() => void save(), AUTOSAVE_AFTER);
      }
    },
    [disk, save],
  );

  // Left before the time was up: saved right away.
  useEffect(() => {
    if (!autosave || !path) return;
    return () => {
      window.clearTimeout(timers.current.save);
      if (!unsavedOf(place, path)) return;
      const { onSaved, onError } = latestOptions.current;
      void saveDocument(place, path).then(
        () => onSaved?.(path),
        (err) => errorCode(err) !== "fileChanged" && onError(err),
      );
    };
  }, [shown, autosave]);
  useEffect(() => () => window.clearTimeout(timers.current.live), [shown]);

  /** Gives up the user's changes for what is on disk. */
  const discard = useCallback(() => {
    const { place, path } = latestOptions.current;
    if (!path) return;
    window.clearTimeout(timers.current.save);
    dropUnsaved(place, path);
    setComparing(false);
    reload();
  }, [reload]);

  const text = current ? (unsaved?.content ?? disk?.content ?? null) : null;
  const previewed = (unsaved ? (live ?? unsaved.content) : text) ?? current?.text?.content ?? "";
  const head = useMemo(() => headOf(previewed), [previewed]);
  const kind = current?.preview ?? null;
  // A picture's source alone (SVG) or its preview; the others also side by side.
  const canPreview = !!kind && !conflict;
  const mode: Mode =
    !canPreview || (current!.text && sourceOnce && !(options.fresh && text !== null && prefs.asBoth.includes(kind)))
      ? "source"
      : !current!.text
        ? "preview"
        : text !== null && prefs.asBoth.includes(kind)
          ? "both"
          : prefs.asSource.includes(kind)
            ? "source"
            : "preview";
  const setMode = (next: Mode) => {
    if (!kind) return;
    setSourceOnce(false);
    // The part around a line may start in the middle of the document.
    if (next !== "source") setLine(undefined);
    const without = (kinds: ViewerPrefs["asSource"]) => kinds.filter((k) => k !== kind);
    setPrefs({
      asSource: [...without(prefs.asSource), ...(next === "source" ? [kind] : [])],
      asBoth: [...without(prefs.asBoth), ...(next === "both" ? [kind] : [])],
    });
  };

  const fileUrl = current?.token && current.file ? previewUrl(current.token, current.file) : null;
  const imageUrl = useCallback(
    (address: string) => {
      if (!fileUrl) return null;
      // `img\logo.png`, as written on Windows; Markdown hands the backslash over escaped.
      const src = address.replace(/\\|%5c/gi, "/");
      // `/docs/logo.png` starts at the repository, as on GitHub.
      const top = previewUrl(new URL(fileUrl).pathname.split("/")[1], "");
      try {
        const url = new URL(src.replace(/^\//, ""), src.startsWith("/") ? top : fileUrl);
        if (url.protocol !== new URL(fileUrl).protocol) return null;
        // Asked for again when the task's files change.
        url.searchParams.set("v", `${stamp}-${refreshes}`);
        return url.href;
      } catch {
        return null;
      }
    },
    [fileUrl, stamp, refreshes],
  );

  return {
    place,
    path,
    line,
    opened: options.opened,
    file: current,
    readLine,
    reading,
    /** All of the text, with the user's changes; null when the file can only be shown. */
    text,
    /** What the previews show: a moment behind the typing. */
    previewText: head.text,
    /** The lines of a long file its preview shows; null when it shows them all. */
    previewLines: head.total > 0 ? { to: head.lines, total: head.total } : null,
    disk,
    unsaved: !!unsaved,
    /** Its unsaved changes would be gone after a restart. */
    notKept: !!unsaved && !isKept(place, path!),
    /** Nothing can be shown: the file isn't there, or can't be read. */
    missing: !!path && loaded === shown && !file,
    outside,
    conflict,
    comparing,
    setComparing,
    mode,
    setMode,
    canPreview: canPreview && !!current?.text,
    canShowBoth: canPreview && text !== null && kind !== "image",
    fileUrl,
    // The same address until the file changes, so a page isn't loaded again each time the task changes something else.
    freshUrl: fileUrl && `${fileUrl}?v=${current?.version}-${refreshes}`,
    imageUrl,
    change,
    save,
    discard,
    reload,
    refresh,
  };
}
