import { useEffect, useMemo, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import {
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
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
import { api, type Task, type TaskFileContent, type TaskFileEntry } from "../lib/api";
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
import { isMac } from "../lib/platform";
import { terminalFor } from "../lib/terminals";
import { Popover } from "./AgentMenu";
import { ContextMenu, type MenuEntry } from "./ContextMenu";
import { useOptionalTaskContext } from "./TaskContext";

const PREFS_KEY = "duolo.filesPanel.prefs";

interface ViewerPrefs {
  treePosition: "right" | "left";
  wordWrap: boolean;
  showWhitespace: boolean;
  scrollPastEnd: boolean;
}

const DEFAULT_PREFS: ViewerPrefs = {
  treePosition: "right",
  wordWrap: true,
  showWhitespace: false,
  scrollPastEnd: false,
};

function loadPrefs(): ViewerPrefs {
  try {
    const raw = JSON.parse(localStorage.getItem(PREFS_KEY) ?? "null");
    if (!raw || typeof raw !== "object") return DEFAULT_PREFS;
    return {
      treePosition: raw.treePosition === "left" ? "left" : "right",
      wordWrap: typeof raw.wordWrap === "boolean" ? raw.wordWrap : true,
      showWhitespace: typeof raw.showWhitespace === "boolean" ? raw.showWhitespace : false,
      scrollPastEnd: typeof raw.scrollPastEnd === "boolean" ? raw.scrollPastEnd : false,
    };
  } catch {
    return DEFAULT_PREFS;
  }
}

function savePrefs(prefs: ViewerPrefs) {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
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
  onSelectedChange,
  onError,
}: {
  task: Task;
  stamp: string;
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
  const [selected, setSelected] = useState<string | null>(null);
  const [file, setFile] = useState<TaskFileContent | null>(null);
  const [reading, setReading] = useState(false);
  const [showTree, setShowTree] = useState(true);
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
    onSelectedChange?.(path);
  };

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
    setSelected(null);
    onSelectedChange?.(null);
    setFile(null);
    setReading(false);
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
      .readTaskFile(task.id, selected)
      .then((content) => {
        if (call === readLatest.current) setFile(content);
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
  }, [task.id, selected, stamp]);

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
    () => (file && !file.binary && !file.tooLarge ? highlightLines(file.content, file.path) : []),
    [file],
  );

  const segments = selected ? selected.split("/") : [];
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
        run: () => void api.openDocument(node.path, task).catch(onError),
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
        {selected && (
          <button type="button" className="icon-btn" title={t("files.copyRelativePath")} onClick={copyPath}>
            {copied ? <Check size={13} strokeWidth={1.75} /> : <Copy size={13} strokeWidth={1.75} />}
          </button>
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
        className={`files-split ${treeHiddenCls}`}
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
          ) : !file ? null : file.binary ? (
            <p className="review-note changes-empty">{t("changes.binary")}</p>
          ) : file.tooLarge ? (
            <p className="review-note changes-empty">{t("changes.tooLarge")}</p>
          ) : (
            <div className={codeCls}>
              {lines.map((tokens, i) => (
                <div key={i} className="files-code-line">
                  <span className="files-code-ln">{i + 1}</span>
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
              {file.truncated && <p className="review-note changes-empty">{t("files.fileTruncated")}</p>}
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
