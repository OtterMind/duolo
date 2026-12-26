import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useReducer,
  useState,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { AtSign, ChevronLeft, ChevronRight, Eye, ImagePlus, Plus, Search, X } from "lucide-react";
import { errorMessage, useT } from "../i18n";
import { api, type Image, type Task } from "../lib/api";
import { draftOf, resetDrafts, setDraft } from "../lib/drafts";
import { composing, kbd, matches } from "../lib/platform";
import { TaskNumber } from "../lib/taskNumber";
import type { ContextChoice, Reference, TaskSource } from "../ui";

type Source = TaskSource & { title: string };
type Sources = Record<string, Source>;

/** Tests only: start every test without the drafts of the previous one. */
export function forgetDrafts() {
  resetDrafts();
  returned.clear();
}

/** A sent message taken back, to go on writing it. */
type Returned = { text: string; images: Image[] };
/** The open chat input of each task. */
const composers = new Map<number, (message: Returned) => void>();
/** Taken back while the task's chat was closed: for its input when it opens again. */
const returned = new Map<number, Returned[]>();

/** Puts a message taken back into the task's chat input, also when that was closed before the agent gave it back. */
export function returnToInput(task: number, message: Returned) {
  const composer = composers.get(task);
  if (composer) composer(message);
  else returned.set(task, [...(returned.get(task) ?? []), message]);
}

/** This chat input takes the messages of `task` taken back (`returnToInput`). */
export function useReturned(task: number, take: (message: Returned) => void) {
  const latest = useRef(take);
  latest.current = take;
  useEffect(() => {
    const composer = (message: Returned) => latest.current(message);
    composers.set(task, composer);
    const waiting = returned.get(task) ?? [];
    returned.delete(task);
    // The last one first: each goes before what is there.
    waiting.reverse().forEach(composer);
    return () => {
      if (composers.get(task) === composer) composers.delete(task);
    };
  }, [task]);
}

export function mentionAt(text: string, caret: number) {
  const match = text.slice(0, caret).match(/(?:^|[\s(\[，。]|[\u3040-\u9fff])@([^\s@]*)$/u);
  return match ? { start: caret - match[1].length - 1, caret, term: match[1] } : null;
}

export function withReferences(text: string, refs: Reference[], heading: string) {
  return refs.length ? `${text}\n\n${heading}\n${JSON.stringify({ duoloContext: refs })}` : text;
}

/** Whether a sent message carries references to sessions after what the user typed. */
export const hasContext = (text: string) => text.includes('\n{"duoloContext":[');

/** What the user typed and the references sent along; null without any. Only our own single-line payload counts. */
function splitContext(text: string): { typed: string; labels: string[]; context: string } | null {
  const offset = text.lastIndexOf('\n{"duoloContext":[');
  if (offset < 0) return null;
  try {
    const payload = text.slice(offset + 1);
    const refs = JSON.parse(payload).duoloContext;
    if (
      Array.isArray(refs) &&
      refs.length &&
      JSON.stringify({ duoloContext: refs }) === payload &&
      refs.every((r) => typeof r?.label === "string" && r.data && typeof r.data === "object")
    ) {
      const split = text.lastIndexOf("\n\n", offset);
      if (split >= 0 && !text.slice(split + 2, offset).includes("\n")) {
        return { typed: text.slice(0, split), labels: refs.map((r) => r.label), context: text.slice(split + 2) };
      }
    }
  } catch {
    /* Ordinary message with a similar suffix. */
  }
  return null;
}

/** A sent message without the references that went along: to write it again. */
export const typedText = (text: string) => splitContext(text)?.typed ?? text;

/** Folds the references. Never interpret the attached data as Markdown. */
export function UserMessage({ text }: { text: string }) {
  const sent = splitContext(text);
  if (!sent) return <>{text}</>;
  return (
    <>
      {sent.typed}
      <details className="ctx-sent">
        <summary>{sent.labels.map((label) => "@" + label).join(" · ")}</summary>
        <pre className="ctx-preview selectable">{sent.context}</pre>
      </details>
    </>
  );
}

function ReferencePreview({ item }: { item: Reference }) {
  const { columns, rows, ...rest } = item.data;
  const grid =
    item.presentation === "table" &&
    Array.isArray(columns) &&
    columns.length > 0 &&
    columns.every((c) => typeof c === "string") &&
    Array.isArray(rows) &&
    rows.every((row) => Array.isArray(row) && row.length === columns.length);
  return (
    <section className="ctx-item">
      <strong>{item.label}</strong>
      {grid && (
        <table>
          <thead>
            <tr>
              {columns.map((column, i) => (
                <th key={i}>{column}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((row, i) => (
              <tr key={i}>
                {row.map((cell: unknown, j: number) => (
                  <td key={j}>{cell == null ? <em>null</em> : typeof cell === "string" ? cell : JSON.stringify(cell)}</td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      )}
      <pre>{JSON.stringify(grid ? rest : item.data, null, 2)}</pre>
    </section>
  );
}

function sameReference(a: Reference, b: Reference) {
  if (a.source && a.id) return a.source === b.source && a.version === b.version && a.id === b.id;
  return JSON.stringify(a.data) === JSON.stringify(b.data);
}

export const referenceBytes = (refs: Reference[]) => new TextEncoder().encode(JSON.stringify(refs)).length;
const tooLarge = (refs: Reference[]) => refs.length > 12 || referenceBytes(refs) > 65536;

function useWorkspace(task: Task) {
  const t = useT();
  const [sources, setSources] = useState<Sources>({});
  const [active, setActive] = useState<string | null>(null);
  type Selection = { refs: Reference[]; recent: Reference[]; notice: string };
  const [{ refs, recent, notice }, update] = useReducer((state: Selection, fn: (s: Selection) => Selection) => fn(state), {
    refs: [],
    recent: [],
    notice: "",
  });
  const setRefs = (next: Reference[] | ((old: Reference[]) => Reference[])) =>
    update((s) => ({ ...s, refs: typeof next === "function" ? next(s.refs) : next }));
  const setNotice = (value: string) => update((s) => ({ ...s, notice: value }));
  // The task page unmounts when another task is opened (and remounts when the writing agent changes), so what was
  // typed must outlive it until it is sent or cleared. References are not kept: they point at versions a mounted
  // panel publishes, so they would come back as expired.
  const [text, setText] = useState(() => draftOf(task.id));
  useEffect(() => setDraft(task.id, text), [task.id, text]);

  const [focus, setFocus] = useState(0);
  const publish = useCallback((id: string, source: Source | null) => {
    setSources((old) => {
      const next = { ...old };
      if (source) next[id] = source;
      else delete next[id];
      return next;
    });
  }, []);

  const versions = JSON.stringify(
    Object.values(sources)
      .filter((s) => s.versions)
      .map((s) => [s.source, s.versions, !!s.unavailable]),
  );
  const provider = (ref: Reference) =>
    Object.values(sources).find((s) => s.source === ref.source && !!ref.version && s.versions?.includes(ref.version));
  const valid = (ref: Reference) => !ref.version || !!provider(ref);
  const unavailable = refs.map((ref) => provider(ref)?.unavailable).find(Boolean);
  useLayoutEffect(() => {
    if (refs.some((r) => !valid(r))) {
      setRefs(refs.filter(valid));
      setNotice(t("error.contextExpired"));
    }
    if (recent.some((r) => !valid(r))) update((s) => ({ ...s, recent: s.recent.filter(valid) }));
  }, [versions, refs, recent, t]);
  const attach = useCallback(
    (ref: Reference) => {
      update((s) => {
        const refs = [...s.refs.filter((r) => !sameReference(r, ref)), ref];
        if (tooLarge(refs)) return { ...s, notice: t("error.contextSize") };
        return { refs, recent: [ref, ...s.recent.filter((r) => !sameReference(r, ref))].slice(0, 3), notice: "" };
      });
      setFocus((i) => i + 1);
    },
    [t],
  );
  const appendText = useCallback((snippet: string) => {
    setText((prev) => {
      const glue = prev && !/\s$/.test(prev) ? " " : "";
      return `${prev}${glue}${snippet}`;
    });
    setFocus((i) => i + 1);
  }, []);
  const message = (value: string) => withReferences(value, refs, t("context.heading"));
  const take = () => {
    setRefs([]);
    return () => setRefs((current) => [...refs.filter((r) => !current.some((c) => sameReference(c, r))), ...current]);
  };
  return {
    task,
    sources,
    publish,
    versions,
    unavailable,
    notice,
    setNotice,
    refs,
    attach,
    setRefs,
    take,
    message,
    text,
    setText,
    appendText,
    active,
    setActive,
    recent: recent.filter((ref) => !provider(ref)?.unavailable),
    focus,
  };
}

const Workspace = createContext<ReturnType<typeof useWorkspace> | null>(null);
export function TaskContext({ task, children }: { task: Task; children: ReactNode }) {
  return (
    <TaskNumber.Provider value={task.id}>
      <Workspace.Provider value={useWorkspace(task)}>{children}</Workspace.Provider>
    </TaskNumber.Provider>
  );
}
export function useTaskSources() {
  return useContext(Workspace)?.sources ?? {};
}
export function useTaskContext() {
  return useContext(Workspace)!;
}
export function useOptionalTaskContext() {
  return useContext(Workspace);
}

interface Menu {
  start: number;
  caret: number;
  term: string;
  fromButton?: boolean;
  items?: ContextChoice[];
  search?: (term: string) => Promise<ContextChoice[]>;
  loading?: boolean;
  error?: string;
}

const shortcut = "⌘⇧U";

type PickerItem = ContextChoice | { label: string; pickImages(): Promise<void> };

export function useReferences({
  input,
  returnFocus,
  pickImages,
}: {
  input?: RefObject<HTMLTextAreaElement>;
  returnFocus?: () => void;
  pickImages?: () => Promise<void>;
}) {
  const t = useT();
  const draft = useTaskContext();
  const { task, text, setText, sources, attach, refs, setRefs, focus } = draft;
  const [menu, setMenu] = useState<Menu | null>(null);
  const [index, setIndex] = useState(0);
  const [preview, setPreview] = useState<boolean | Reference>(false);
  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (input && list.current) list.current.scrollTop = list.current.scrollHeight;
  }, [input, focus]);
  const popover = useRef<HTMLDivElement>(null);
  const anchor = useRef<HTMLButtonElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const serial = useRef(0);
  const close = () => {
    serial.current++;
    setMenu(null);
    setIndex(0);
  };
  useEffect(() => {
    if (focus && input) input.current?.focus();
  }, [focus, input]);
  useEffect(() => {
    if (!menu && !preview) return;
    const outside = (e: PointerEvent) => {
      const target = e.target as Node;
      if (!anchor.current?.closest(input ? ".chat-input" : ".task-footer-main")?.contains(target)) setPreview(false);
      if (!popover.current?.contains(target) && !anchor.current?.contains(target) && target !== input?.current) close();
    };
    window.addEventListener("pointerdown", outside);
    return () => window.removeEventListener("pointerdown", outside);
  }, [menu, input, preview]);
  useEffect(() => {
    popover.current?.querySelector(".is-on")?.scrollIntoView({ block: "nearest" });
  }, [index]);

  const resources = useRef(draft.versions);
  useLayoutEffect(() => {
    if (resources.current !== draft.versions) {
      resources.current = draft.versions;
      if (menu?.items) close();
    }
  }, [draft.versions]);
  useEffect(() => {
    const lookup = menu?.search;
    if (!lookup) return;
    const term = menu.term;
    const ticket = ++serial.current;
    setMenu((current) => current && { ...current, items: [], loading: true, error: undefined });
    const timer = window.setTimeout(
      () => {
        lookup(term).then(
          (items) => {
            if (serial.current === ticket) setMenu((current) => current && { ...current, items, loading: false });
          },
          (e) => {
            if (serial.current === ticket)
              setMenu((current) => current && { ...current, loading: false, error: errorMessage(t, e) });
          },
        );
      },
      term ? 180 : 0,
    );
    return () => {
      clearTimeout(timer);
      if (serial.current === ticket) serial.current++;
    };
  }, [menu?.search, menu?.term, t]);
  const recent = menu && !menu.items ? draft.recent.filter((r) => !refs.some((c) => sameReference(c, r))) : [];
  const root: PickerItem[] = [
    ...recent,
    ...(menu?.fromButton && pickImages ? [{ label: t("chat.addImage"), pickImages }] : []),
    ...(!task.host
      ? [
          {
            label: t("context.file"),
            load: async () => {
              const ticket = serial.current;
              const file = await open({ defaultPath: task.worktree, multiple: false, directory: false });
              if (ticket !== serial.current) return [];
              if (file) {
                select({
                  kind: "file",
                  source: "workspace",
                  id: file,
                  alias: "file:" + file.split(/[/\\]/).pop(),
                  label: file.split(/[/\\]/).pop() || file,
                  data: { file },
                });
              } else close();
              return [];
            },
          },
        ]
      : []),
    ...(!task.inPlace
      ? [
          {
            label: t("changes.title"),
            load: async () => {
              const changes = await api.taskChanges(task.id);
              return changes.files.map(({ path, kind }) => ({
                kind: "change",
                source: "git",
                alias: "change:" + path.split("/").pop(),
                label: path,
                data: { path, kind, base: changes.from },
              }));
            },
          },
          {
            kind: "branch",
            source: "git",
            alias: "branch:" + task.branch,
            label: task.branch,
            data: { branch: task.branch, base: task.base },
          },
        ]
      : []),
    ...Object.values(sources).flatMap(({ title, choices }) => (choices ? [{ label: title, load: choices }] : [])),
    ...(menu?.term ? Object.values(sources).flatMap((source) => source.suggestions ?? []) : []),
  ];
  const items = (menu?.items ?? root).filter(
    (item, i) =>
      (menu?.search || item.label.toLowerCase().includes(menu?.term.toLowerCase() ?? "")) &&
      (i < recent.length || "load" in item || "pickImages" in item || !recent.some((r) => sameReference(r, item))),
  );
  const select = (item: PickerItem) => {
    if (!menu) return;
    if ("pickImages" in item) {
      close();
      if (input && menu.term) setText(text.slice(0, menu.start) + text.slice(menu.caret));
      void item.pickImages();
      return;
    }
    if ("load" in item) {
      if (menu.loading) return;
      const ticket = ++serial.current;
      if (item.more) {
        setMenu({ ...menu, loading: true, error: undefined });
        item.load().then(
          (page) => {
            if (ticket === serial.current)
              setMenu(
                (current) =>
                  current && { ...current, loading: false, items: [...(current.items ?? []).filter((i) => i !== item), ...page] },
              );
          },
          (e) => {
            if (ticket === serial.current)
              setMenu((current) => current && { ...current, loading: false, error: errorMessage(t, e) });
          },
        );
        return;
      }
      const caret = input ? menu.caret - menu.term.length : 0;
      if (input && menu.term) {
        setText(text.slice(0, caret) + text.slice(menu.caret));
        requestAnimationFrame(() => input?.current?.setSelectionRange(caret, caret));
      }
      const next = { ...menu, caret, term: "", items: [], search: item.search, error: undefined };
      setIndex(0);
      setMenu({ ...next, loading: true });
      if (item.search) return;
      item.load().then(
        (choices) => {
          if (serial.current === ticket) setMenu((current) => current && { ...current, loading: false, items: choices });
        },
        (err) => {
          if (serial.current === ticket)
            setMenu((current) => current && { ...current, loading: false, error: errorMessage(t, err) });
        },
      );
      return;
    }
    const { start, caret } = menu;
    close();
    if (input) setText(text.slice(0, start) + text.slice(caret));
    attach(item);
    returnFocus?.();
    requestAnimationFrame(() => input?.current?.setSelectionRange(start, start));
  };
  const show = () => {
    close();
    setPreview(false);
    const caret = input ? (input.current?.selectionStart ?? text.length) : 0;
    setMenu({ start: caret, caret, term: "", fromButton: true });
    input?.current?.focus();
  };
  useEffect(() => {
    if (menu && !input) search.current?.focus();
  }, [!!menu, input]);
  useEffect(() => {
    const key = (event: Event) => {
      const e = (event as CustomEvent<globalThis.KeyboardEvent>).detail;
      const pane = anchor.current?.closest(".pane");
      if (!anchor.current || (pane?.closest(".panes.is-split") && !pane.classList.contains("is-active"))) return;
      if (
        e.defaultPrevented ||
        e.repeat ||
        composing(e) ||
        !matches(e, shortcut) ||
        document.querySelector('[aria-modal="true"], .scrim, .context-menu')
      )
        return;
      e.preventDefault();
      if (menu) {
        close();
        returnFocus?.();
      } else show();
    };
    window.addEventListener("duolo:task-shortcut", key);
    return () => window.removeEventListener("duolo:task-shortcut", key);
  });
  const change = (el: HTMLTextAreaElement) => {
    setText(el.value);
    const caret = el.selectionStart;
    const term = menu?.fromButton ? el.value.slice(menu.start, caret) : "";
    const hit =
      menu?.fromButton && caret >= menu.start && !/[\s@]/u.test(term)
        ? { start: menu.start, caret, term }
        : mentionAt(el.value, caret);
    if (!hit) return close();
    setPreview(false);
    setIndex(0);
    if (menu?.start === hit.start) setMenu({ ...menu, ...hit });
    else {
      serial.current++;
      setMenu(hit);
    }
  };
  const onKey = (e: KeyboardEvent<HTMLTextAreaElement | HTMLInputElement>) => {
    if (composing(e.nativeEvent)) return false;
    if (!menu) {
      if (!preview || e.key !== "Escape") return false;
      setPreview(false);
      e.preventDefault();
      e.stopPropagation();
      return true;
    }
    if (e.key === "Escape") {
      close();
      returnFocus?.();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      if (items.length) setIndex((index + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length);
    } else if ((e.key === "Enter" || e.key === "Tab") && !e.shiftKey) {
      if (items[index]) select(items[index]);
      else {
        close();
        returnFocus?.();
      }
    } else {
      if (input && ["ArrowLeft", "ArrowRight", "End", "Home"].includes(e.key)) close();
      return false;
    }
    e.preventDefault();
    e.stopPropagation();
    return true;
  };
  useEffect(() => {
    if (!refs.length || (typeof preview === "object" && !refs.includes(preview))) setPreview(false);
  }, [refs, preview]);
  const add = t("context.add");
  const previewLabel = t(input ? "context.preview" : "context.previewRefs");
  const button = (
    <button
      ref={anchor}
      type="button"
      className={input ? "icon-btn chat-attach" : "ctx-trigger"}
      title={add + " · " + kbd(shortcut)}
      aria-label={add}
      aria-expanded={!!menu}
      onClick={() => {
        if (menu) {
          close();
          returnFocus?.();
        } else show();
      }}
    >
      {input ? (
        <Plus size={16} />
      ) : (
        <>
          <AtSign size={15} />
          <span>{add}</span>
        </>
      )}
    </button>
  );
  const bar = (
    <div className="ctx-bar">
      {draft.notice && !menu && (
        <button className="ctx-preview" role="alert" onClick={() => draft.setNotice("")}>
          {draft.notice} <X size={12} />
        </button>
      )}
      {menu && (
        <div
          className={menu.fromButton ? "ctx-menu from-button" : "ctx-menu"}
          ref={popover}
          onMouseDown={(e) => {
            if (e.target !== search.current) e.preventDefault();
          }}
        >
          {!input && (
            <label className="ctx-search">
              <Search size={14} />
              <input
                ref={search}
                type="text"
                value={menu.term}
                placeholder={t("context.search")}
                aria-label={t("context.search")}
                onChange={(e) => {
                  setMenu({ ...menu, term: e.target.value });
                  setIndex(0);
                }}
                onKeyDown={onKey}
              />
              <kbd>{kbd(shortcut)}</kbd>
            </label>
          )}
          {!!recent.length && !menu.term && <small>{t("context.recent")}</small>}
          {menu.items && (
            <button
              onClick={() => {
                close();
                const caret = input ? menu.caret - menu.term.length : 0;
                if (input) setText(text.slice(0, caret) + text.slice(menu.caret));
                setMenu({ start: menu.start, caret, term: "", fromButton: menu.fromButton });
                requestAnimationFrame(() => input?.current?.setSelectionRange(caret, caret));
              }}
            >
              <ChevronLeft size={13} />
              {t("onboard.back")}
            </button>
          )}
          {(items.length === 0 || menu.error || menu.loading) && (
            <small>{menu.loading ? t("common.pleaseWait") : menu.error || t("mobile.empty.filtered")}</small>
          )}
          {items.map((item, i) => (
            <button className={index === i ? "is-on" : ""} key={i} onClick={() => select(item)}>
              {"pickImages" in item && <ImagePlus size={14} />}
              <span className="grow ellipsis">{item.label}</span>
              {"load" in item && <ChevronRight size={13} />}
            </button>
          ))}
        </div>
      )}
      {!!refs.length && (
        <>
          <div className="ctx-chips">
            <div className="ctx-ref-list" ref={list}>
              {refs.map((ref, i) => {
                const remove = t("context.remove", { name: ref.label });
                const discard = () => {
                  setRefs(refs.filter((r) => r !== ref));
                  input?.current?.focus();
                };
                const label = (
                  <>
                    <AtSign size={12} />
                    <span className="ellipsis">{ref.label}</span>
                  </>
                );
                if (!input)
                  return (
                    <button key={i} title={remove} onClick={discard}>
                      {label}
                      <X size={12} />
                    </button>
                  );
                return (
                  <span className="ctx-chip" key={i}>
                    <button
                      type="button"
                      className="ctx-chip-label"
                      title={ref.label}
                      aria-expanded={preview === ref}
                      onClick={() => {
                        setPreview(preview === ref ? false : ref);
                        input.current?.focus();
                      }}
                    >
                      {label}
                    </button>
                    <button type="button" className="ctx-remove" title={remove} aria-label={remove} onClick={discard}>
                      <X size={12} />
                    </button>
                  </span>
                );
              })}
            </div>
            <button
              className="ctx-preview-toggle"
              title={previewLabel}
              aria-label={previewLabel}
              aria-expanded={preview === true}
              onClick={() => {
                setPreview(preview !== true);
                input?.current?.focus();
              }}
            >
              <Eye size={14} />
              {!input && refs.length > 1 && refs.length}
            </button>
          </div>
          {preview && (
            <div className="ctx-preview selectable">
              {typeof preview === "object" ? (
                <ReferencePreview item={preview} />
              ) : (
                <>
                  {input && text.trim() && <p>{text.trim()}</p>}
                  {refs.map((item, i) => (
                    <ReferencePreview key={i} item={item} />
                  ))}
                </>
              )}
            </div>
          )}
        </>
      )}
    </div>
  );
  return { bar, button, change, onKey, close };
}
