// The user's own notes: text files in ~/DuoloProjects/DuoloNotes, saved as they are typed, and any other file on this
// computer opened to look at or edit (saved with ⌘S).

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { ExternalLink, FileText, FolderOpen, MoreHorizontal, Search, Send, SquarePen, X } from "lucide-react";

import { errorCode, useI18n } from "../i18n";
import { api, type Note, type Task } from "../lib/api";
import { bindDocuments, type DocumentChoice } from "../lib/documentLinks";
import { mention, nameOf, parentOf } from "../lib/filePaths";
import { isMac } from "../lib/platform";
import { noteName, onNotesRequest, openedFiles, placeOf, saveOpenedFiles } from "../lib/notes";
import { dropUnsaved, moveUnsaved, setUnsaved, unsavedIn, unsavedOf, useUnsaved, type Place } from "../lib/unsaved";
import { saveDocument, savingOf, useDocument } from "../lib/useDocument";
import { useSaveKey } from "../lib/useSaveKey";
import { useViewerPrefs } from "../lib/viewerPrefs";
import { Popover } from "./AgentMenu";
import type { ConfirmSpec } from "./Confirm";
import { ContextMenu, type MenuEntry } from "./ContextMenu";
import { documentEntries } from "./documentMenu";
import { DocumentPane, DocumentTools } from "./DocumentPane";
import { NameInput } from "./FilesPanel";

const SEARCH_AFTER = 200;
const LAST_KEY = "duolo.notes.last";

/** A note (`path` in the notes' folder) or another file (`path` is absolute). */
interface Shown {
  path: string;
  note: boolean;
  /** The line a link pointed at, and a number that tells the times one was followed apart. */
  line?: number;
  opened?: number;
}

function lastShown(): Shown | null {
  try {
    const last = JSON.parse(localStorage.getItem(LAST_KEY) ?? "null");
    return typeof last?.path === "string" ? { path: last.path, note: !!last.note } : null;
  } catch {
    return null;
  }
}

export function NotesPage({
  tasks,
  onSendTo,
  onNewTask,
  onConfirm,
  onError,
}: {
  /** The tasks a note can be sent to, the likeliest first. */
  tasks: Task[];
  onSendTo(task: Task, text: string): void;
  onNewTask(text: string): void;
  onConfirm(spec: ConfirmSpec): void;
  onError(err: unknown): void;
}) {
  const { t, locale } = useI18n();
  const [dir, setDir] = useState<string | null>(null);
  const [notes, setNotes] = useState<Note[] | null>(null);
  const [query, setQuery] = useState("");
  const [files, setFiles] = useState(openedFiles);
  const [shown, setShown] = useState<Shown | null>(lastShown);
  const [fresh, setFresh] = useState<string | null>(null);
  const [naming, setNaming] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ at: { x: number; y: number }; entries: MenuEntry[] } | null>(null);
  const [sending, setSending] = useState(false);
  const [prefs, setPrefs] = useViewerPrefs("duolo.notes.prefs", { asSource: ["markdown", "html"] });
  const latest = useRef(0);
  const links = useRef(0);
  const root = useRef<HTMLDivElement>(null);
  const [choice, setChoice] = useState<DocumentChoice | null>(null);
  useUnsaved();

  const notesPlace = useMemo<Place | null>(() => (dir ? { worktree: dir } : null), [dir]);
  const filePlace = useMemo(() => (shown && !shown.note ? placeOf(shown.path) : null), [shown]);
  const place = shown?.note ? notesPlace : filePlace;

  const show = useCallback((next: Shown | null) => {
    setShown(next);
    try {
      if (next) localStorage.setItem(LAST_KEY, JSON.stringify({ path: next.path, note: next.note }));
      else localStorage.removeItem(LAST_KEY);
    } catch {
      // Opened by hand next time.
    }
  }, []);
  const keepFiles = (next: string[]) => {
    setFiles(next);
    saveOpenedFiles(next);
  };

  const load = useCallback(async () => {
    const call = ++latest.current;
    try {
      const found = await api.listNotes(query);
      if (call === latest.current) setNotes(found);
    } catch (err) {
      if (call === latest.current) onError(err);
    }
  }, [query, onError]);

  useEffect(() => void api.notesDir().then(setDir, onError), [onError]);
  useEffect(() => {
    // Typing in the search asks once it pauses; the first list comes at once.
    const timer = window.setTimeout(() => void load(), query ? SEARCH_AFTER : 0);
    const again = () => void load();
    window.addEventListener("focus", again);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("focus", again);
    };
  }, [load, query]);
  useEffect(() => () => void latest.current++, []);

  const openFile = useCallback(
    (path: string, line?: number) => {
      const opened = ++links.current;
      const inNotes = dir && (path.startsWith(`${dir}/`) || path.startsWith(`${dir}\\`));
      if (inNotes) return show({ path: path.slice(dir.length + 1).replaceAll("\\", "/"), note: true, line, opened });
      setFiles((before) => {
        const next = before.includes(path) ? before : [path, ...before];
        saveOpenedFiles(next);
        return next;
      });
      show({ path, note: false, line, opened });
    },
    [dir, show],
  );
  const pickFile = async () => {
    const picked = await openDialog({ multiple: false, directory: false });
    if (typeof picked === "string") openFile(picked);
  };

  const create = useCallback(async () => {
    if (!notesPlace) return;
    const tried = new Set<string>();
    for (;;) {
      const name = noteName(new Date(), (name) => tried.has(name));
      try {
        await api.createDocument(name, notesPlace);
      } catch (err) {
        // Another note of the same minute, perhaps one the search leaves out of the list.
        if (errorCode(err) === "fileExists" && tried.size < 100) {
          tried.add(name);
          continue;
        }
        return onError(err);
      }
      setQuery("");
      setFresh(name);
      show({ path: name, note: true });
      return void load();
    }
  }, [notesPlace, show, load, onError]);

  useEffect(() => {
    if (!notesPlace) return;
    return onNotesRequest((request) => (request.do === "new" ? void create() : openFile(request.path)));
  }, [notesPlace, create, openFile]);

  const doc = useDocument({
    place: place ?? { worktree: "" },
    path: place && shown ? shown.path : null,
    line: shown?.line,
    opened: shown?.opened,
    fresh: !!shown?.note && fresh === shown.path,
    stamp: "",
    prefs,
    setPrefs,
    autosave: !!shown?.note,
    onSaved: () => void load(),
    onError,
  });

  useSaveKey(root, () => void doc.save());

  // Links in a preview: to another note, or to any file.
  useEffect(() => {
    if (!root.current || !place) return;
    return bindDocuments(root.current, place, onError, setChoice, (document, line) =>
      openFile(/^(?:\/|\\\\|[A-Za-z]:[\\/])/.test(document.path) ? document.path : `${place.worktree.replace(/[\\/]$/, "")}/${document.path}`, line),
    );
  }, [place, openFile, onError]);

  const rename = async (note: Note, name: string | null) => {
    setNaming(null);
    if (!name || !notesPlace) return;
    const folder = parentOf(note.path);
    // Typed without one, it keeps its extension.
    const dot = nameOf(note.path).lastIndexOf(".");
    const full = name.includes(".") || dot <= 0 ? name : name + nameOf(note.path).slice(dot);
    const to = folder ? `${folder}/${full}` : full;
    if (to === note.path) return;
    try {
      await saveDocument(notesPlace, note.path);
      await api.renameDocument(note.path, to, notesPlace);
      moveUnsaved(notesPlace, note.path, to);
      if (shown?.note && shown.path === note.path) show({ path: to, note: true });
    } catch (err) {
      onError(err);
    }
    void load();
  };
  const remove = (note: Note) =>
    onConfirm({
      title: t("files.trashTitle", { name: note.title || nameOf(note.path) }),
      body: t("files.trashFile"),
      action: t("files.trash"),
      danger: true,
      run: async () => {
        await savingOf(notesPlace!, note.path);
        // Before it is gone: leaving it would save what was typed last, and make it again.
        const typed = unsavedOf(notesPlace!, note.path);
        dropUnsaved(notesPlace!, note.path);
        try {
          await api.trashDocument(note.path, notesPlace!);
        } catch (err) {
          if (typed) setUnsaved(notesPlace!, note.path, typed);
          throw err;
        }
        if (shown?.note && shown.path === note.path) show(null);
        await load();
      },
    });
  const closeFile = (path: string) => {
    const close = () => {
      keepFiles(files.filter((f) => f !== path));
      if (shown && !shown.note && shown.path === path) show(null);
    };
    if (!unsavedOf(placeOf(path), path)) return close();
    onConfirm({
      title: t("editor.closeTitle", { name: nameOf(path) }),
      body: t("editor.closeBody"),
      action: t("editor.save"),
      other: {
        label: t("editor.dontSave"),
        run: async () => {
          dropUnsaved(placeOf(path), path);
          close();
        },
      },
      run: async () => {
        await saveDocument(placeOf(path), path);
        close();
      },
    });
  };

  const separator = dir?.includes("\\") ? "\\" : "/";
  const fullPath = (s: Shown) => (s.note ? `${dir}${separator}${s.path.replaceAll("/", separator)}` : s.path);
  const noteMenu = (note: Note): MenuEntry[] => [
    { label: t("files.rename"), run: () => setNaming(note.path) },
    { label: t("files.copyFullPath"), run: () => void navigator.clipboard.writeText(fullPath({ path: note.path, note: true })).catch(() => {}) },
    { label: t(isMac ? "task.reveal" : "task.openFolder"), run: () => void api.reveal(fullPath({ path: note.path, note: true })).catch(onError) },
    { sep: true },
    { label: t("files.trash"), danger: true, run: () => remove(note) },
  ];
  /** What an agent reads is the file: what was just typed is written first. */
  const send = async (go: (text: string) => void) => {
    setSending(false);
    if (!shown || !place) return;
    try {
      await saveDocument(place, shown.path);
      go(mention(fullPath(shown)));
    } catch (err) {
      onError(err);
      doc.reload();
    }
  };

  const when = (ms: number) => {
    const date = new Date(ms);
    const today = date.toDateString() === new Date().toDateString();
    return date.toLocaleString(locale, today ? { hour: "numeric", minute: "2-digit" } : { month: "numeric", day: "numeric" });
  };
  const note = shown?.note ? notes?.find((n) => n.path === shown.path) : undefined;
  // Those the search or the folder doesn't have, but with changes that aren't saved (refused when it was left).
  const refused = notesPlace && notes ? unsavedIn(notesPlace).filter((path) => !notes.some((n) => n.path === path)) : [];
  const rows = [...refused.map((path): Note => ({ path, title: nameOf(path), excerpt: "", modified: 0 })), ...(notes ?? [])];

  return (
    <div className="notes-page" ref={root}>
      <div className="topbar" data-tauri-drag-region>
        <strong className="topbar-title ellipsis" data-tauri-drag-region>
          {shown ? (shown.note ? note?.title || nameOf(shown.path) : nameOf(shown.path)) : t("notes.title")}
        </strong>
        <span className="topbar-meta ellipsis" title={shown ? fullPath(shown) : undefined} data-tauri-drag-region>
          {shown && dir && (doc.unsaved ? t("editor.unsaved") : shown.note ? shown.path : parentOf(shown.path))}
        </span>
        <span className="grow" data-tauri-drag-region />
        {shown && doc.file && (
          <>
            <DocumentTools doc={doc} />
            <span className="dropdown-anchor">
              <button
                type="button"
                className={`icon-btn ${sending ? "is-on" : ""}`}
                title={t("notes.send")}
                aria-label={t("notes.send")}
                aria-expanded={sending}
                onClick={() => setSending((s) => !s)}
              >
                <Send size={14} strokeWidth={1.75} />
              </button>
              {sending && (
                <Popover style={{ right: 0, left: "auto" }} onClose={() => setSending(false)}>
                  <div className="menu-list notes-send">
                    <button type="button" className="menu-item" onClick={() => void send(onNewTask)}>
                      <span className="grow">{t("notes.sendNew")}</span>
                    </button>
                    {tasks.length > 0 && <div className="menu-sep" />}
                    {tasks.map((task) => (
                      <button key={task.id} type="button" className="menu-item" onClick={() => void send((text) => onSendTo(task, text))}>
                        <span className="grow ellipsis">{task.title}</span>
                      </button>
                    ))}
                  </div>
                </Popover>
              )}
            </span>
            <button
              type="button"
              className="icon-btn"
              title={t("files.openDefault")}
              aria-label={t("files.openDefault")}
              onClick={() => void api.openDocument(shown.path, place!).catch(onError)}
            >
              <ExternalLink size={14} strokeWidth={1.75} />
            </button>
          </>
        )}
      </div>
      <div className="notes-body">
        <div className="notes-list">
          <div className="files-filter-wrap">
            <Search size={12} strokeWidth={1.75} className="files-filter-ico" />
            <input
              type="text"
              className="files-filter"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t("notes.search")}
              aria-label={t("notes.search")}
            />
            <button type="button" className="icon-btn" title={t("notes.openFile")} aria-label={t("notes.openFile")} onClick={() => void pickFile()}>
              <FolderOpen size={14} strokeWidth={1.75} />
            </button>
            <button type="button" className="icon-btn" title={t("notes.new")} aria-label={t("notes.new")} onClick={() => void create()}>
              <SquarePen size={14} strokeWidth={1.75} />
            </button>
          </div>
          <div className="notes-rows">
            {files.length > 0 && !query && (
              <>
                <div className="notes-heading">{t("notes.files")}</div>
                {files.map((path) => (
                  <div key={path} className={`notes-file ${shown && !shown.note && shown.path === path ? "is-on" : ""}`}>
                    <button type="button" className="notes-file-open" title={path} onClick={() => show({ path, note: false })}>
                      <FileText size={13} strokeWidth={1.6} />
                      <span className="ellipsis">{nameOf(path)}</span>
                      {unsavedOf(placeOf(path), path) && <span className="notes-unsaved" title={t("editor.unsaved")} />}
                    </button>
                    <button type="button" className="icon-btn" title={t("notes.closeFile")} aria-label={t("notes.closeFile")} onClick={() => closeFile(path)}>
                      <X size={12} strokeWidth={1.75} />
                    </button>
                  </div>
                ))}
                <div className="notes-heading">{t("notes.title")}</div>
              </>
            )}
            {notes && rows.length === 0 && <p className="review-note changes-empty">{t(query ? "notes.noMatch" : "notes.empty")}</p>}
            {rows.map((note) =>
              naming === note.path ? (
                <div key={note.path} className="notes-row">
                  <NameInput initial={nameOf(note.path)} label={t("files.rename")} onDone={(name) => void rename(note, name)} />
                </div>
              ) : (
                <div
                  key={note.path}
                  className={`notes-row ${shown?.note && shown.path === note.path ? "is-on" : ""}`}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    setMenu({ at: { x: e.clientX, y: e.clientY }, entries: noteMenu(note) });
                  }}
                >
                  <button type="button" className="notes-row-open" title={note.path} onClick={() => show({ path: note.path, note: true })}>
                    <span className="notes-row-title ellipsis">{note.title || nameOf(note.path)}</span>
                    <span className="notes-row-meta ellipsis">
                      {note.modified > 0 && when(note.modified)}
                      {note.excerpt && ` · ${note.excerpt}`}
                    </span>
                  </button>
                  {notesPlace && unsavedOf(notesPlace, note.path) && <span className="notes-unsaved" title={t("editor.unsaved")} />}
                  <button
                    type="button"
                    className="icon-btn"
                    title={t("common.more")}
                    aria-label={t("common.more")}
                    onClick={(e) => {
                      const box = e.currentTarget.getBoundingClientRect();
                      setMenu({ at: { x: box.left, y: box.bottom + 4 }, entries: noteMenu(note) });
                    }}
                  >
                    <MoreHorizontal size={13} strokeWidth={1.75} />
                  </button>
                </div>
              ),
            )}
          </div>
        </div>
        <div className="files-viewer">
          {shown && place ? (
            <DocumentPane doc={doc} prefs={prefs} focus={fresh === shown.path} onOpenOutside={(path) => void api.openDocument(path, place).catch(onError)} />
          ) : (
            <div className="files-empty">
              <SquarePen size={22} strokeWidth={1.5} className="dim" />
              <div className="files-empty-title">{t("notes.emptyTitle")}</div>
              <div className="files-empty-hint notes-hint">{t("notes.emptyHint", { path: dir ?? "" })}</div>
              <div className="notes-actions">
                <button type="button" className="btn primary" onClick={() => void create()}>
                  {t("notes.new")}
                </button>
                <button type="button" className="btn" onClick={() => void pickFile()}>
                  {t("notes.openFile")}
                </button>
              </div>
            </div>
          )}
        </div>
      </div>
      {choice && (
        <ContextMenu
          at={choice.at}
          entries={choice.menu ? documentEntries(t, choice.menu) : choice.paths.map((path) => ({ label: path, run: () => choice.open(path) }))}
          onDismiss={() => setChoice(null)}
        />
      )}
      {menu && <ContextMenu at={menu.at} entries={menu.entries} onDismiss={() => setMenu(null)} />}
    </div>
  );
}
