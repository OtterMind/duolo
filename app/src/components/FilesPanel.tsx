import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import {
  Check,
  ChevronDown,
  ChevronRight,
  Code2,
  Copy,
  ExternalLink,
  Eye,
  FileCode2,
  FileText,
  Folder,
  FolderOpen,
  ListCollapse,
  ListTree,
  MoreHorizontal,
  Search,
} from "lucide-react";

import { errorMessage, useT } from "../i18n";
import { api, type DocumentView, type Task, type TaskFileEntry } from "../lib/api";
import {
  clampTreeWidth,
  DEFAULT_TREE_WIDTH,
  loadTreeWidth,
  MAX_TREE_WIDTH,
  MIN_TREE_WIDTH,
  resizeTreeWidth,
  saveTreeWidth,
} from "../lib/filesTree";
import { writerOf } from "../lib/format";
import { highlightLines } from "../lib/highlight";
import { isMac, previewUrl } from "../lib/platform";
import type { OpenFile } from "../lib/sidePanel";
import { terminalFor } from "../lib/terminals";
import { Popover } from "./AgentMenu";
import { ContextMenu, type MenuEntry } from "./ContextMenu";
import { useOptionalTaskContext } from "./TaskContext";

const DocumentMarkdown = lazy(() => import("./DocumentMarkdown"));

const PREFS_KEY = "duolo.filesPanel.prefs";
// Version 2 moved the default tree position from right to left. Older saves stored "right" along with any other
// preference, so it says nothing about what the user chose and falls back to the new default.
const PREFS_VERSION = 2;

interface ViewerPrefs {
  treePosition: "right" | "left";
  wordWrap: boolean;
  showWhitespace: boolean;
  scrollPastEnd: boolean;
  /** Kinds of files last shown as source rather than previewed. */
  asSource: NonNullable<DocumentView["preview"]>[];
}

const DEFAULT_PREFS: ViewerPrefs = {
  treePosition: "left",
  wordWrap: true,
  showWhitespace: false,
  scrollPastEnd: false,
  asSource: [],
};

function loadPrefs(): ViewerPrefs {
  try {
    const raw = JSON.parse(localStorage.getItem(PREFS_KEY) ?? "null");
    if (!raw || typeof raw !== "object") return DEFAULT_PREFS;
    return {
      treePosition: raw.version === PREFS_VERSION && raw.treePosition === "right" ? "right" : "left",
      wordWrap: typeof raw.wordWrap === "boolean" ? raw.wordWrap : true,
      showWhitespace: typeof raw.showWhitespace === "boolean" ? raw.showWhitespace : false,
      scrollPastEnd: typeof raw.scrollPastEnd === "boolean" ? raw.scrollPastEnd : false,
      asSource: Array.isArray(raw.asSource) ? raw.asSource : [],
    };
  } catch {
    return DEFAULT_PREFS;
  }
}

function savePrefs(prefs: ViewerPrefs) {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify({ ...prefs, version: PREFS_VERSION }));
  } catch {
    // Storage unavailable (private mode or quota).
  }
}

function joinWorktreePath(root: string, rel: string): string {
  const isWin = /^[A-Za-z]:[/\\]/.test(root) || root.includes("\\");
  const sep = isWin ? "\\" : "/";
  const normRoot = isWin ? root.replaceAll("/", "\\") : root;
  const isDriveRoot = isWin && /^[A-Za-z]:\\$/.test(normRoot);
  const base = normRoot === "/" || isDriveRoot ? normRoot : normRoot.replace(/[\\/]+$/, "");
  const cleanRel = rel.replace(/^[\\/]+/, "");
  const tail = isWin ? cleanRel.replaceAll("/", "\\") : cleanRel;
  if (!tail) return base;
  return base.endsWith(sep) ? `${base}${tail}` : `${base}${sep}${tail}`;
}

function parentRelPath(rel: string): string {
  const slash = rel.lastIndexOf("/");
  return slash > 0 ? rel.slice(0, slash) : "";
}

function renderWithWhitespace(text: string): ReactNode {
  const parts: ReactNode[] = [];
  let plain = "";
  let key = 0;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (ch === " " || ch === "\t") {
      if (plain) {
        parts.push(plain);
        plain = "";
      }
      parts.push(
        <span key={key++} className="tok-ws">
          {ch === "\t" ? "→\t" : "·"}
        </span>,
      );
    } else {
      plain += ch;
    }
  }
  if (plain) parts.push(plain);
  return parts;
}

type GitStatus = "added" | "modified";

interface TreeNode {
  name: string;
  path: string;
  dir: boolean;
  children: TreeNode[];
  status: GitStatus | null;
}

const CODE_EXT: Record<string, true> = {
  ts: true, tsx: true, js: true, jsx: true, mjs: true, cjs: true, rs: true, py: true, go: true,
  java: true, kt: true, swift: true, c: true, cc: true, cpp: true, h: true, hpp: true, cs: true,
  rb: true, php: true, sh: true, zsh: true, bash: true, sql: true, json: true, toml: true,
  yaml: true, yml: true, css: true, scss: true, html: true, xml: true, svelte: true, vue: true,
};

function isCodeFile(name: string): boolean {
  const dot = name.lastIndexOf(".");
  return dot > 0 && CODE_EXT[name.slice(dot + 1).toLowerCase()] === true;
}

function buildTree(entries: TaskFileEntry[], statusMap: Map<string, GitStatus>): TreeNode[] {
  const root: TreeNode[] = [];
  const byPath = new Map<string, TreeNode>();

  for (const entry of entries) {
    const slash = entry.path.lastIndexOf("/");
    const parentPath = slash >= 0 ? entry.path.slice(0, slash) : "";
    const name = slash >= 0 ? entry.path.slice(slash + 1) : entry.path;
    const node: TreeNode = {
      name,
      path: entry.path,
      dir: entry.dir,
      children: [],
      status: entry.dir ? null : (statusMap.get(entry.path) ?? null),
    };
    byPath.set(entry.path, node);
    const parent = parentPath ? byPath.get(parentPath) : null;
    if (parent) parent.children.push(node);
    else root.push(node);
  }

  // Propagate child git status upward so parent directories display status dots like Claude Desktop.
  const propagate = (nodes: TreeNode[]): GitStatus | null => {
    let agg: GitStatus | null = null;
    for (const node of nodes) {
      const s = node.dir ? propagate(node.children) : node.status;
      if (node.dir) node.status = s;
      if (s === "modified") agg = "modified";
      else if (s === "added" && agg !== "modified") agg = "added";
    }
    return agg;
  };
  propagate(root);
  return root;
}

function filterTree(nodes: TreeNode[], query: string): TreeNode[] {
  const out: TreeNode[] = [];
  for (const node of nodes) {
    if (node.dir) {
      const matchedChildren = filterTree(node.children, query);
      if (node.name.toLowerCase().includes(query) || matchedChildren.length > 0) {
        out.push({ ...node, children: matchedChildren });
      }
    } else if (node.path.toLowerCase().includes(query)) {
      out.push(node);
    }
  }
  return out;
}

export function FilesPanel({
  task,
  stamp,
  file: opened,
  onSelectedChange,
  onError,
}: {
  task: Task;
  stamp: string;
  /** The file to show: one opened from a link, or picked here before the tab was hidden. */
  file?: OpenFile | null;
  onSelectedChange?(path: string | null): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [entries, setEntries] = useState<TaskFileEntry[] | null>(null);
  const [truncated, setTruncated] = useState(false);
  const [loading, setLoading] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [statusMap, setStatusMap] = useState<Map<string, GitStatus>>(() => new Map());
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string | null>(opened?.path ?? null);
  const [line, setLine] = useState(opened?.line);
  const [file, setFile] = useState<DocumentView | null>(null);
  /** The line `file` was read for: a long file's part depends on it. */
  const [readLine, setReadLine] = useState<number>();
  /** For this file only: a link to a line shows the source, whatever its kind was last shown as. */
  const [sourceOnce, setSourceOnce] = useState(opened?.line !== undefined);
  const [reloads, setReloads] = useState(0);
  const [reading, setReading] = useState(false);
  // A file opened from a link gets the room; the tree is one click away.
  const [showTree, setShowTree] = useState(!opened || !!opened.picked);
  const [prefs, setPrefs] = useState<ViewerPrefs>(loadPrefs);
  const [moreOpen, setMoreOpen] = useState(false);
  const [contextMenu, setContextMenu] = useState<{ at: { x: number; y: number }; node: TreeNode } | null>(null);
  const [copied, setCopied] = useState(false);
  const [treeWidth, setTreeWidth] = useState<number>(loadTreeWidth);
  const [splitWidth, setSplitWidth] = useState(0);
  const [dragging, setDragging] = useState(false);
  const filterRef = useRef<HTMLInputElement>(null);
  const splitRef = useRef<HTMLDivElement>(null);
  const treeWidthRef = useRef(treeWidth);
  treeWidthRef.current = treeWidth;
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const copyTimer = useRef<number | null>(null);
  const latest = useRef(0);
  const readLatest = useRef(0);
  const taskCtx = useOptionalTaskContext();

  const updatePrefs = (patch: Partial<ViewerPrefs>) => {
    setPrefs((prev) => {
      const next = { ...prev, ...patch };
      savePrefs(next);
      return next;
    });
  };

  const pickFile = (path: string | null) => {
    setSelected(path);
    setLine(undefined);
    setSourceOnce(false);
    onSelectedChange?.(path);
  };

  useEffect(() => {
    if (!opened) return;
    setSelected(opened.path);
    setLine(opened.line);
    setSourceOnce(opened.line !== undefined);
  }, [opened?.opened]);

  const load = () => {
    const call = ++latest.current;
    setLoading(true);
    api
      .taskFiles(task.id)
      .then((res) => {
        if (call !== latest.current) return;
        setFailure(null);
        setEntries(res.entries);
        setTruncated(res.truncated);
      })
      .catch((err) => {
        if (call === latest.current) setFailure(errorMessage(t, err));
      })
      .finally(() => {
        if (call === latest.current) setLoading(false);
      });

    if (task.inPlace) {
      setStatusMap(new Map());
      return;
    }
    api
      .taskChanges(task.id)
      .then((changes) => {
        if (call !== latest.current) return;
        const map = new Map<string, GitStatus>();
        for (const f of changes.files) {
          if (f.kind === "added") map.set(f.path, "added");
          else if (f.kind === "modified" || f.kind === "renamed") map.set(f.path, "modified");
        }
        setStatusMap(map);
      })
      .catch(() => {
        // Status dots are optional metadata; file browsing still works without git diff.
      });
  };

  useEffect(() => {
    latest.current++;
    readLatest.current++;
    setEntries(null);
    setTruncated(false);
    setLoading(false);
    setFailure(null);
    setStatusMap(new Map());
    setExpanded(new Set());
    setQuery("");
    setContextMenu(null);
  }, [task.id]);

  useEffect(() => {
    return () => {
      latest.current++;
      readLatest.current++;
      if (copyTimer.current != null) window.clearTimeout(copyTimer.current);
      dragCleanupRef.current?.();
    };
  }, []);

  useEffect(() => {
    const el = splitRef.current;
    if (!el) return;
    const measure = () => setSplitWidth(el.getBoundingClientRect().width);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useEffect(load, [task.id, stamp]);

  useEffect(() => {
    if (!selected) {
      setFile(null);
      setReading(false);
      return;
    }
    const call = ++readLatest.current;
    setReading(true);
    api
      .viewDocument(selected, task, { line, exact: true })
      .then((content) => {
        if (call !== readLatest.current) return;
        setFile(content);
        setReadLine(line);
      })
      .catch((err) => {
        if (call === readLatest.current) {
          setFile(null);
          onError(err);
        }
      })
      .finally(() => {
        if (call === readLatest.current) setReading(false);
      });
  }, [task.id, task.worktree, task.host, selected, line, stamp, reloads]);

  const tree = useMemo(() => buildTree(entries ?? [], statusMap), [entries, statusMap]);
  const needle = query.trim().toLowerCase();
  const shownTree = useMemo(() => (needle ? filterTree(tree, needle) : tree), [tree, needle]);

  const toggleDir = (path: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };

  const renderNodes = (nodes: TreeNode[], depth: number) =>
    nodes.map((node) => {
      const isOpen = needle.length > 0 || expanded.has(node.path);
      const statusCls = node.status === "added" ? "is-added" : node.status === "modified" ? "is-modified" : "";
      if (node.dir) {
        return (
          <div key={node.path}>
            <button
              type="button"
              className={`files-tree-row ${statusCls}`}
              style={{ paddingLeft: `${8 + depth * 12}px` }}
              onClick={() => toggleDir(node.path)}
              onContextMenu={(e) => {
                e.preventDefault();
                setContextMenu({ at: { x: e.clientX, y: e.clientY }, node });
              }}
              title={node.path}
              data-context={contextMenu?.node.path === node.path ? "true" : undefined}
            >
              <span className="files-tree-chev">
                {isOpen ? <ChevronDown size={12} strokeWidth={1.75} /> : <ChevronRight size={12} strokeWidth={1.75} />}
              </span>
              {isOpen ? <FolderOpen size={13} strokeWidth={1.6} /> : <Folder size={13} strokeWidth={1.6} />}
              <span className="files-tree-name ellipsis">{node.name}</span>
              {node.status && <span className={`files-status-dot is-${node.status}`} />}
            </button>
            {isOpen && node.children.length > 0 && renderNodes(node.children, depth + 1)}
          </div>
        );
      }
      return (
        <button
          key={node.path}
          type="button"
          className={`files-tree-row ${statusCls} ${selected === node.path ? "is-on" : ""}`}
          style={{ paddingLeft: `${22 + depth * 12}px` }}
          onClick={() => pickFile(node.path)}
          onContextMenu={(e) => {
            e.preventDefault();
            setContextMenu({ at: { x: e.clientX, y: e.clientY }, node });
          }}
          title={node.path}
          data-context={contextMenu?.node.path === node.path ? "true" : undefined}
        >
          {isCodeFile(node.name) ? <FileCode2 size={13} strokeWidth={1.6} /> : <FileText size={13} strokeWidth={1.6} />}
          <span className="files-tree-name ellipsis">{node.name}</span>
          {node.status && (
            <span className={`files-status-letter is-${node.status}`}>{node.status === "added" ? "A" : "M"}</span>
          )}
        </button>
      );
    });

  const lines = useMemo(
    () => (file?.text ? highlightLines(file.text.content, file.path) : []),
    [file],
  );
  const firstLine = file?.text?.firstLine ?? 1;
  const preview =
    file?.preview && !(file.text && (sourceOnce || prefs.asSource.includes(file.preview))) ? file.preview : null;
  const fileUrl = file?.token && file.file ? previewUrl(file.token, file.file) : null;
  // The same address until the file changes, so a page isn't loaded again each time the task changes something else.
  const freshUrl = fileUrl && `${fileUrl}?v=${file?.version}-${reloads}`;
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
        url.searchParams.set("v", `${stamp}-${reloads}`);
        return url.href;
      } catch {
        return null;
      }
    },
    [fileUrl, stamp, reloads],
  );
  const showAs = (source: boolean) => {
    if (!file?.preview) return;
    const kind = file.preview;
    setSourceOnce(false);
    // The part around a line may start in the middle of the document.
    if (!source) setLine(undefined);
    updatePrefs({ asSource: [...prefs.asSource.filter((k) => k !== kind), ...(source ? [kind] : [])] });
  };

  const codeRef = useRef<HTMLDivElement>(null);
  const scrolledTo = useRef("");
  useEffect(() => {
    if (!line || !file?.text || preview || file.path !== selected || readLine !== line) return;
    const place = `${opened?.opened}:${file.path}:${line}`;
    const row = codeRef.current?.children[Math.min(line, file.text.totalLines) - firstLine];
    // Once per link: the file being read again leaves the user where they are.
    if (scrolledTo.current === place || !row) return;
    scrolledTo.current = place;
    row.scrollIntoView({ block: "center" });
  }, [file, readLine, line, preview, selected, opened?.opened, firstLine]);

  const segments = selected ? selected.split(/[\\/]/).filter(Boolean) : [];
  const openOutside = (path: string) => void api.openDocument(path, task).catch(onError);
  const copyPath = () => {
    if (!selected) return;
    void navigator.clipboard
      .writeText(selected)
      .then(() => {
        if (copyTimer.current != null) window.clearTimeout(copyTimer.current);
        setCopied(true);
        copyTimer.current = window.setTimeout(() => {
          copyTimer.current = null;
          setCopied(false);
        }, 1200);
      })
      .catch(() => {});
  };

  const focusFilter = () => {
    setShowTree(true);
    window.requestAnimationFrame(() => filterRef.current?.focus());
  };

  const writer = writerOf(task) ?? task.agents[0];
  const attachToAgent = (relPath: string) => {
    if (!writer) return;
    if (writer.surface === "chat") {
      taskCtx?.appendText(`@${relPath} `);
      return;
    }
    const key = { task: task.id, agent: writer.id };
    void api
      .sendText(key, `@${relPath} `, false)
      .then(() => terminalFor(key)?.term.focus())
      .catch(onError);
  };

  const contextEntries = (node: TreeNode): MenuEntry[] => {
    const fullPath = joinWorktreePath(task.worktree, node.path);
    const dirFullPath = node.dir ? fullPath : joinWorktreePath(task.worktree, parentRelPath(node.path));
    const items: MenuEntry[] = [];
    if (writer) {
      items.push({ label: t("files.attachContext"), kbd: "@", run: () => attachToAgent(node.path) }, { sep: true });
    }
    items.push(
      { label: t("files.copyRelativePath"), run: () => void navigator.clipboard.writeText(node.path).catch(() => {}) },
      { label: t("files.copyFullPath"), run: () => void navigator.clipboard.writeText(fullPath).catch(() => {}) },
      { sep: true },
      {
        label: t(isMac ? "task.reveal" : "task.openFolder"),
        run: () => void api.reveal(fullPath, task.host).catch(onError),
      },
    );
    if (!node.dir) {
      items.push({
        label: t("files.openDefault"),
        run: () => openOutside(node.path),
      });
    }
    items.push({
      label: t("task.openTerminal"),
      run: () => void api.openTerminal(dirFullPath, task.host).catch(onError),
    });
    return items;
  };

  const effectiveTreeWidth = clampTreeWidth(treeWidth, splitWidth);
  const startTreeResize = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    dragCleanupRef.current?.();
    const startX = e.clientX;
    const containerW = splitRef.current?.getBoundingClientRect().width ?? splitWidth;
    const startW = clampTreeWidth(treeWidthRef.current, containerW);
    let latestW = startW;
    const prevCursor = document.body.style.cursor;
    const prevUserSelect = document.body.style.userSelect;
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
    setDragging(true);

    const stop = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      window.removeEventListener("mouseup", stop);
      window.removeEventListener("blur", stop);
      document.body.style.cursor = prevCursor;
      document.body.style.userSelect = prevUserSelect;
      setDragging(false);
      saveTreeWidth(latestW);
      dragCleanupRef.current = null;
    };
    const onMove = (ev: PointerEvent) => {
      if ((ev.buttons & 1) === 0) {
        stop();
        return;
      }
      const next = resizeTreeWidth(startW, ev.clientX - startX, prefs.treePosition, containerW);
      latestW = next;
      setTreeWidth(next);
    };

    dragCleanupRef.current = stop;
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
    window.addEventListener("mouseup", stop);
    window.addEventListener("blur", stop);
  };
  const resetTreeWidth = () => {
    const containerW = splitRef.current?.getBoundingClientRect().width ?? splitWidth;
    const reset = clampTreeWidth(DEFAULT_TREE_WIDTH, containerW);
    setTreeWidth(reset);
    saveTreeWidth(reset);
  };

  const treeHiddenCls = showTree ? (prefs.treePosition === "left" ? "is-tree-left" : "") : "is-tree-hidden";
  const codeCls = [
    "files-code",
    "selectable",
    prefs.wordWrap ? "" : "is-nowrap",
    prefs.scrollPastEnd ? "is-scroll-past-end" : "",
  ]
    .filter(Boolean)
    .join(" ");

  const range = file?.text;
  const rangeNote = range?.truncated && (
    <p className="review-note changes-empty">
      {t("files.linesShown", { from: range.firstLine, to: range.firstLine + range.shownLines - 1, total: range.totalLines })}
    </p>
  );

  return (
    <div className="files-panel">
      <div className="sp-subbar">
        <span className="grow ellipsis files-crumb" title={selected ?? undefined}>
          {segments.map((seg, i) => (
            <span key={i}>
              {i > 0 && <span className="files-crumb-sep"> / </span>}
              <span className={i === segments.length - 1 ? "files-crumb-name" : "meta"}>{seg}</span>
            </span>
          ))}
        </span>
        {file?.preview && file.text && (
          <span className="segmented">
            <button
              type="button"
              className={`icon-btn ${preview ? "is-on" : ""}`}
              title={t("files.preview")}
              aria-label={t("files.preview")}
              aria-pressed={!!preview}
              onClick={() => showAs(false)}
            >
              <Eye size={13} strokeWidth={1.75} />
            </button>
            <button
              type="button"
              className={`icon-btn ${preview ? "" : "is-on"}`}
              title={t("files.source")}
              aria-label={t("files.source")}
              aria-pressed={!preview}
              onClick={() => showAs(true)}
            >
              <Code2 size={13} strokeWidth={1.75} />
            </button>
          </span>
        )}
        {selected && (
          <>
            <button type="button" className="icon-btn" title={t("files.openDefault")} onClick={() => openOutside(selected)}>
              <ExternalLink size={13} strokeWidth={1.75} />
            </button>
            <button type="button" className="icon-btn" title={t("files.copyPath")} onClick={copyPath}>
              {copied ? <Check size={13} strokeWidth={1.75} /> : <Copy size={13} strokeWidth={1.75} />}
            </button>
          </>
        )}
        <button
          type="button"
          className="icon-btn"
          title={t("files.collapseAll")}
          disabled={expanded.size === 0}
          onClick={() => setExpanded(new Set())}
        >
          <ListCollapse size={13} strokeWidth={1.75} />
        </button>
        <button
          type="button"
          className={`icon-btn ${showTree ? "is-on" : ""}`}
          title={t("files.showTree")}
          aria-pressed={showTree}
          onClick={() => setShowTree((s) => !s)}
        >
          <ListTree size={13} strokeWidth={1.75} />
        </button>
        <span className="dropdown-anchor">
          <button
            type="button"
            className={`icon-btn ${moreOpen ? "is-on" : ""}`}
            title={t("files.moreOptions")}
            aria-label={t("files.moreOptions")}
            aria-expanded={moreOpen}
            onClick={() => setMoreOpen((o) => !o)}
          >
            <MoreHorizontal size={14} strokeWidth={1.75} />
          </button>
          {moreOpen && (
            <Popover style={{ right: 0, left: "auto" }} onClose={() => setMoreOpen(false)}>
              <div className="menu-list files-more-menu">
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => {
                    setMoreOpen(false);
                    focusFilter();
                  }}
                >
                  <span className="grow">{t("files.goToFile")}</span>
                </button>
                <div className="menu-sep" />
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => setShowTree((s) => !s)}
                >
                  <span className="grow">{t("files.showTree")}</span>
                  <span className="files-menu-check">{showTree && <Check size={13} strokeWidth={2} />}</span>
                </button>
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => updatePrefs({ treePosition: prefs.treePosition === "right" ? "left" : "right" })}
                >
                  <span className="grow">{t("files.treePosition")}</span>
                  <span className="files-menu-val">
                    {t(prefs.treePosition === "right" ? "files.treeRight" : "files.treeLeft")}
                  </span>
                </button>
                <button
                  type="button"
                  className="menu-item"
                  disabled={expanded.size === 0}
                  onClick={() => {
                    setExpanded(new Set());
                    setMoreOpen(false);
                  }}
                >
                  <span className="grow">{t("files.collapseAll")}</span>
                </button>
                <div className="menu-sep" />
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => updatePrefs({ wordWrap: !prefs.wordWrap })}
                >
                  <span className="grow">{t("files.wordWrap")}</span>
                  <span className="files-menu-check">{prefs.wordWrap && <Check size={13} strokeWidth={2} />}</span>
                </button>
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => updatePrefs({ showWhitespace: !prefs.showWhitespace })}
                >
                  <span className="grow">{t("files.showWhitespace")}</span>
                  <span className="files-menu-check">
                    {prefs.showWhitespace && <Check size={13} strokeWidth={2} />}
                  </span>
                </button>
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => updatePrefs({ scrollPastEnd: !prefs.scrollPastEnd })}
                >
                  <span className="grow">{t("files.scrollPastEnd")}</span>
                  <span className="files-menu-check">
                    {prefs.scrollPastEnd && <Check size={13} strokeWidth={2} />}
                  </span>
                </button>
                <div className="menu-sep" />
                <button
                  type="button"
                  className="menu-item"
                  disabled={loading}
                  onClick={() => {
                    setMoreOpen(false);
                    setReloads((n) => n + 1);
                    load();
                  }}
                >
                  <span className="grow">{t("changes.refresh")}</span>
                </button>
              </div>
            </Popover>
          )}
        </span>
      </div>
      <div
        ref={splitRef}
        className={`files-split ${treeHiddenCls} ${dragging ? "is-resizing" : ""}`}
        style={{ "--files-tree-width": `${effectiveTreeWidth}px` } as CSSProperties}
      >
        <div className="files-viewer">
          {!selected ? (
            <div className="files-empty">
              <Folder size={22} strokeWidth={1.5} className="dim" />
              <div className="files-empty-title">{t("files.emptyTitle")}</div>
              <div className="files-empty-hint">{t("files.emptyHint")}</div>
            </div>
          ) : reading && !file ? (
            <p className="review-note changes-empty">{t("changes.loading")}</p>
          ) : !file ? null : preview === "image" && freshUrl ? (
            <div className="files-image">
              <img src={freshUrl} alt={segments[segments.length - 1]} />
            </div>
          ) : preview === "html" && freshUrl ? (
            <>
              {/<script\b/i.test(file.text?.content ?? "") && <p className="files-note">{t("files.scriptsOff")}</p>}
              {/* Never add allow-scripts or allow-same-origin: the page can come from anyone (see documents.rs). */}
              <iframe className="files-page" sandbox="" referrerPolicy="no-referrer" src={freshUrl} title={segments[segments.length - 1]} />
            </>
          ) : preview === "markdown" && file.text ? (
            <div className="files-doc selectable">
              <Suspense fallback={null}>
                <DocumentMarkdown
                  text={file.text.content}
                  folder={file.path.replace(/[\\/]?[^\\/]*$/, "")}
                  imageUrl={imageUrl}
                />
              </Suspense>
              {rangeNote}
            </div>
          ) : !file.text ? (
            <div className="files-empty">
              <div className="files-empty-hint">{t("files.noViewer")}</div>
              <button type="button" className="btn" onClick={() => openOutside(file.path)}>{t("files.openDefault")}</button>
            </div>
          ) : (
            <div className={codeCls} ref={codeRef}>
              {lines.map((tokens, i) => (
                <div key={i} className={`files-code-line ${firstLine + i === line ? "is-target" : ""}`}>
                  <span className="files-code-ln">{firstLine + i}</span>
                  <span className="files-code-text">
                    {tokens.length === 0
                      ? " "
                      : tokens.map((tok, j) => {
                          const content = prefs.showWhitespace ? renderWithWhitespace(tok.text) : tok.text;
                          return tok.kind ? (
                            <span key={j} className={`tok-${tok.kind}`}>
                              {content}
                            </span>
                          ) : (
                            <span key={j}>{content}</span>
                          );
                        })}
                  </span>
                </div>
              ))}
              {rangeNote}
            </div>
          )}
        </div>
        {showTree && (
          <div
            className={`files-resizer ${dragging ? "is-dragging" : ""}`}
            role="separator"
            aria-orientation="vertical"
            aria-label={t("files.showTree")}
            aria-valuenow={effectiveTreeWidth}
            aria-valuemin={MIN_TREE_WIDTH}
            aria-valuemax={MAX_TREE_WIDTH}
            onPointerDown={startTreeResize}
            onDoubleClick={resetTreeWidth}
          />
        )}
        {showTree && (
          <div className="files-tree-col">
            <div className="files-filter-wrap">
              <Search size={12} strokeWidth={1.75} className="files-filter-ico" />
              <input
                ref={filterRef}
                type="text"
                className="files-filter"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("files.filterPlaceholder")}
                aria-label={t("files.filterPlaceholder")}
              />
            </div>
            <div className="files-tree">
              {entries == null && failure ? (
                <p className="review-note changes-empty changes-error selectable">{failure}</p>
              ) : entries == null ? (
                <p className="review-note changes-empty">{t("changes.loading")}</p>
              ) : shownTree.length === 0 ? (
                <p className="review-note changes-empty">{t("files.noMatch")}</p>
              ) : (
                <>
                  {renderNodes(shownTree, 0)}
                  {truncated && <p className="files-tree-more meta">{t("files.truncated")}</p>}
                </>
              )}
            </div>
          </div>
        )}
      </div>
      {contextMenu && (
        <ContextMenu
          at={contextMenu.at}
          entries={contextEntries(contextMenu.node)}
          onDismiss={() => setContextMenu(null)}
        />
      )}
    </div>
  );
}
